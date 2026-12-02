//! Reading a Find and dealing with it are one gesture, not two (2 Dec
//! 2026). Used as a daily mail client, Riddle had the person read a Find in
//! the Finds pane and then meet the same message bold in the Inbox; press
//! `e` on a Know Find they had just read; and find a Find they had read in
//! the Inbox still open in Finds. Three rules close the loop:
//!
//! - Resolving or dismissing a Find marks its messages read. Undo puts the
//!   labels back with the Find.
//! - Marking read every message of an open or snoozed Know Find resolves it
//!   as `ResolvedBy::Read`: knowing it was the work.
//! - Marking one of those messages unread again reopens a Know Find that
//!   reading closed, so "come back to this" means what it says.
//!
//! Do, Pay, Review and the rest stay open until dealt with: reading a bill
//! does not pay it. The read marks go through `apply_labels`, so the
//! account's projection and the dev build's Hold / Ask / Allow apply as
//! they do to ⇧I. A read mark that fails leaves the message bold, which is
//! the truth; it never fails the resolve it rode on.

use crate::mail_state::{apply_labels, restore_labels, LabelSnapshot, UNREAD};
use async_trait::async_trait;
use riddle_actions::{Action, ActionContext, ActionResult, Preview};
use riddle_core::*;
use riddle_errors::Result;
use riddle_finds::FindService;
use riddle_observability::{rwarn, Category};
use riddle_store::repo;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The Find Actions whose closing also reads the mail.
const READS_ON_CLOSE: [&str; 2] = ["resolve_find", "dismiss_find"];

/// The Find Actions with `resolve_find` and `dismiss_find` wrapped so that
/// closing a Find marks its messages read.
pub fn wrap(actions: Vec<Arc<dyn Action>>) -> Vec<Arc<dyn Action>> {
    actions
        .into_iter()
        .map(|a| {
            if READS_ON_CLOSE.contains(&a.meta().name.as_str()) {
                Arc::new(MarksSourcesRead(a)) as Arc<dyn Action>
            } else {
                a
            }
        })
        .collect()
}

/// One account's messages a close marked read, as they were before.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadMarks {
    dig_id: DigId,
    items: Vec<LabelSnapshot>,
}

/// A Find Action that also marks the Find's messages read. The inner
/// Action's restore data gains `read`, which an undo recorded before this
/// wrapper simply lacks.
pub struct MarksSourcesRead(pub Arc<dyn Action>);

#[async_trait]
impl Action for MarksSourcesRead {
    fn meta(&self) -> ActionMeta {
        let mut m = self.0.meta();
        m.projected = true;
        m
    }
    fn confirmation_for(&self, ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        self.0.confirmation_for(ctx, args)
    }
    async fn validate(&self, ctx: &ActionContext, args: &Value) -> Result<()> {
        self.0.validate(ctx, args).await
    }
    async fn preview(&self, ctx: &ActionContext, args: &Value) -> Result<Preview> {
        self.0.preview(ctx, args).await
    }
    fn proposal_subject(&self, args: &Value) -> Option<String> {
        self.0.proposal_subject(args)
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let mut r = self.0.execute(ctx, args).await?;
        let Ok(find) = serde_json::from_value::<Find>(r.value.clone()) else {
            return Ok(r);
        };
        let marks = mark_sources_read(ctx, &find);
        if marks.is_empty() {
            return Ok(r);
        }
        r.affected.extend(
            marks
                .iter()
                .flat_map(|m| m.items.iter())
                .map(|s| EntityRef::new(EntityKind::Message, &s.message_id)),
        );
        if let UndoInfo::Undoable { restore, .. } = &mut r.undo {
            if let Some(o) = restore.as_object_mut() {
                o.insert("read".into(), serde_json::to_value(&marks)?);
            }
        }
        Ok(r)
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = self.0.undo(ctx, restore.clone()).await?;
        let marks: Vec<ReadMarks> = restore
            .get("read")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        for m in marks {
            if let Err(e) = unread_again(ctx, &m) {
                rwarn!(
                    Category::Actions,
                    "could not mark {} messages of dig {} unread again: {}",
                    m.items.len(),
                    m.dig_id,
                    e.message
                );
            }
        }
        Ok(r)
    }
}

fn unread_again(ctx: &ActionContext, m: &ReadMarks) -> Result<usize> {
    let dig = repo::digs::get(&ctx.services.stores.index(), &m.dig_id)?
        .ok_or_else(|| riddle_errors::RiddleError::not_found("Dig is gone"))?;
    let store = ctx.services.stores.dig(&dig.id)?;
    restore_labels(ctx, &dig, &store, &m.items, &[UNREAD], "unread")
}

/// Mark the Find's messages read, account by account; what changed, for
/// undo. Failures are reported and skipped.
fn mark_sources_read(ctx: &ActionContext, find: &Find) -> Vec<ReadMarks> {
    let mut by_dig: BTreeMap<DigId, Vec<MessageId>> = BTreeMap::new();
    for s in &find.sources {
        by_dig
            .entry(s.dig_id.clone())
            .or_default()
            .push(s.message_id.clone());
    }
    let mut out = Vec::new();
    for (dig_id, ids) in by_dig {
        let marked = (|| -> Result<Vec<LabelSnapshot>> {
            let dig = repo::digs::get(&ctx.services.stores.index(), &dig_id)?
                .ok_or_else(|| riddle_errors::RiddleError::not_found("Dig is gone"))?;
            let store = ctx.services.stores.dig(&dig.id)?;
            apply_labels(ctx, &dig, &store, &ids, &[], &[UNREAD], "read")
        })();
        match marked {
            Ok(items) if !items.is_empty() => out.push(ReadMarks { dig_id, items }),
            Ok(_) => {}
            Err(e) => rwarn!(
                Category::Actions,
                "could not mark the messages of find {} read in dig {}: {}",
                find.id,
                dig_id,
                e.message
            ),
        }
    }
    out
}

fn service(ctx: &ActionContext) -> FindService {
    FindService::new(
        ctx.services.stores.clone(),
        ctx.services.clock.clone(),
        ctx.services.events.clone(),
    )
}

/// Whether every message of the Find is read. A message no longer in the
/// store has nothing left to read.
fn all_read(ctx: &ActionContext, find: &Find) -> Result<bool> {
    for s in &find.sources {
        let store = ctx.services.stores.dig(&s.dig_id)?;
        if repo::messages::labels_of(&store, &s.message_id)?
            .iter()
            .any(|l| l == UNREAD)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The open or snoozed Know Finds among these messages whose every message
/// is now read, resolved as read. Called after `mark_read` has written the
/// labels; returns what it closed, for the outcome and for undo.
pub(crate) fn settle_know_finds(ctx: &ActionContext, ids: &[MessageId]) -> Vec<Find> {
    let index = ctx.services.stores.index();
    let svc = service(ctx);
    let mut closed: Vec<Find> = Vec::new();
    for id in ids {
        let finds = match repo::finds::for_message(&index, id) {
            Ok(f) => f,
            Err(e) => {
                rwarn!(
                    Category::Actions,
                    "could not read the finds of a message: {}",
                    e.message
                );
                continue;
            }
        };
        for f in finds {
            let open = matches!(f.status, FindStatus::Open | FindStatus::Snoozed);
            if !open || f.find_type != FindType::Know || closed.iter().any(|c| c.id == f.id) {
                continue;
            }
            match all_read(ctx, &f).and_then(|done| {
                if done {
                    svc.resolve(&f.id, ResolvedBy::Read).map(Some)
                } else {
                    Ok(None)
                }
            }) {
                Ok(Some(f)) => closed.push(f),
                Ok(None) => {}
                Err(e) => rwarn!(
                    Category::Actions,
                    "could not resolve find {} as read: {}",
                    f.id,
                    e.message
                ),
            }
        }
    }
    closed
}

/// The Know Finds among these messages that reading closed, opened again:
/// the person marked their mail unread to come back to it.
pub(crate) fn reopen_read_finds(ctx: &ActionContext, ids: &[MessageId]) -> Vec<Find> {
    let index = ctx.services.stores.index();
    let svc = service(ctx);
    let mut opened: Vec<Find> = Vec::new();
    for id in ids {
        let Ok(finds) = repo::finds::for_message(&index, id) else {
            continue;
        };
        for f in finds {
            let read_closed =
                f.status == FindStatus::Resolved && f.resolved_by == Some(ResolvedBy::Read);
            if !read_closed || opened.iter().any(|o| o.id == f.id) {
                continue;
            }
            match svc.reopen(&f.id) {
                Ok(f) => opened.push(f),
                Err(e) => rwarn!(
                    Category::Actions,
                    "could not reopen find {}: {}",
                    f.id,
                    e.message
                ),
            }
        }
    }
    opened
}

/// Undo's half for the Finds: reopen what a read closed, or close again
/// what an unread opened. A Find that has moved on since (resolved by the
/// person, superseded) is left as it is.
pub(crate) fn put_finds_back(ctx: &ActionContext, ids: &[FindId], reopen: bool) -> usize {
    let svc = service(ctx);
    let mut n = 0;
    for id in ids {
        let Ok(f) = svc.get(id) else { continue };
        let result = if reopen {
            (f.status == FindStatus::Resolved && f.resolved_by == Some(ResolvedBy::Read))
                .then(|| svc.reopen(id))
        } else {
            (f.status == FindStatus::Open).then(|| svc.resolve(id, ResolvedBy::Read))
        };
        match result {
            Some(Ok(_)) => n += 1,
            Some(Err(e)) => rwarn!(
                Category::Actions,
                "could not put find {} back: {}",
                id,
                e.message
            ),
            None => {}
        }
    }
    n
}

/// The closed or opened Finds as the outcome names them: ids and titles for
/// the client's toast. Titles go to the person's own screen, never a log.
pub(crate) fn finds_value(finds: &[Find]) -> Value {
    Value::Array(
        finds
            .iter()
            .map(|f| serde_json::json!({ "id": f.id, "title": f.title }))
            .collect(),
    )
}
