//! The fast per-message actions a mail client does a hundred times a day:
//! read, unread, star, trash, spam and not spam (`docs/DAILY_DRIVER_PLAN.md`
//! §3). Each is a label change to Gmail written through the outbox, like
//! `mark_place_read`, so the dev build's Hold / Ask / Allow and the per-Dig
//! projection mode apply unchanged. The store is written at once so the row
//! changes under the key, and Gmail follows; the outbox's conflict check
//! leaves the labels a row itself writes out of the comparison for that
//! reason.
//!
//! Trash and spam are distinct from Spoil and Contamination: those are
//! Riddle's own places and hide nothing in Gmail; trash and spam are for
//! mail that should be gone from Gmail too. Report spam still records the
//! message as Contamination, a correction like `mark_contamination`, so
//! Riddle learns what Gmail learns. Above `BULK_ASK_AT` messages every one of
//! these asks with the count (§11); trash and spam need `Trusted` from an
//! agent, the rest run at `Act`.

use riddle_actions::{Action, ActionContext, ActionResult, Preview};
use riddle_core::*;
use riddle_errors::{Result, RiddleError};
use riddle_mail::actions::util::{dig_and_store, message_ids, message_refs};
use riddle_observability::{rinfo, Category};
use riddle_store::{repo, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// Gmail's label for mail not yet read.
pub const UNREAD: &str = "UNREAD";
pub const STARRED: &str = "STARRED";
pub const TRASH: &str = "TRASH";
pub const SPAM: &str = "SPAM";
pub const INBOX: &str = "INBOX";

/// What one message's labels were before an action touched them, for undo.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelSnapshot {
    pub message_id: MessageId,
    pub labels: Vec<String>,
}

/// Change labels on messages: the store now, Gmail through the outbox when
/// the account's projection allows writes. Returns a snapshot of every
/// message that actually changed; the rest were already as asked.
pub(crate) fn apply_labels(
    ctx: &ActionContext,
    dig: &Dig,
    store: &Store,
    ids: &[MessageId],
    add: &[&str],
    remove: &[&str],
    reason: &str,
) -> Result<Vec<LabelSnapshot>> {
    let mut writes = Vec::new();
    let mut snapshots = Vec::new();
    for id in ids {
        let Some(m) = repo::messages::get(store, &dig.id, id)? else {
            continue;
        };
        let mut labels = m.labels.clone();
        let add: Vec<String> = add
            .iter()
            .filter(|l| !labels.iter().any(|x| x == *l))
            .map(|l| l.to_string())
            .collect();
        let remove: Vec<String> = remove
            .iter()
            .filter(|l| labels.iter().any(|x| x == *l))
            .map(|l| l.to_string())
            .collect();
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        labels.retain(|l| !remove.contains(l));
        labels.extend(add.iter().cloned());
        if dig.projection != ProjectionMode::None {
            riddle_projection::outbox::enqueue(
                store,
                &m,
                &riddle_projection::plan::ProjectionPlan { add, remove },
                reason,
                Some(ctx.activity_id.as_str()),
            )?;
        }
        snapshots.push(LabelSnapshot {
            message_id: m.id.clone(),
            labels: m.labels.clone(),
        });
        writes.push((m.id, labels));
    }
    repo::messages::set_labels_many(store, &writes)?;
    if !writes.is_empty() {
        ctx.services.emit(RiddleEvent::MessagesChanged {
            dig_id: dig.id.clone(),
            count: writes.len() as u64,
        });
        ctx.services.emit(RiddleEvent::SummaryChanged);
    }
    Ok(snapshots)
}

/// Put the labels an action touched back to what a snapshot says, message
/// by message: each one gets exactly the add and remove that returns it to
/// its own earlier state, so one undo over a mixed selection (some starred,
/// some not) restores each row.
pub(crate) fn restore_labels(
    ctx: &ActionContext,
    dig: &Dig,
    store: &Store,
    snapshots: &[LabelSnapshot],
    touched: &[&str],
    reason: &str,
) -> Result<usize> {
    let mut n = 0;
    for snap in snapshots {
        let add: Vec<&str> = touched
            .iter()
            .copied()
            .filter(|l| snap.labels.iter().any(|x| x == l))
            .collect();
        let remove: Vec<&str> = touched
            .iter()
            .copied()
            .filter(|l| !snap.labels.iter().any(|x| x == l))
            .collect();
        n += apply_labels(
            ctx,
            dig,
            store,
            std::slice::from_ref(&snap.message_id),
            &add,
            &remove,
            reason,
        )?
        .len();
    }
    Ok(n)
}

/// Mark messages read or unread: `mark_place_read` and the fast actions
/// share it.
pub(crate) fn set_unread(
    ctx: &ActionContext,
    dig: &Dig,
    ids: &[MessageId],
    unread: bool,
) -> Result<usize> {
    let store = ctx.services.stores.dig(&dig.id)?;
    let (add, remove): (&[&str], &[&str]) = if unread {
        (&[UNREAD], &[])
    } else {
        (&[], &[UNREAD])
    };
    Ok(apply_labels(
        ctx,
        dig,
        &store,
        ids,
        add,
        remove,
        if unread { "unread" } else { "read" },
    )?
    .len())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Restore {
    dig_id: DigId,
    items: Vec<LabelSnapshot>,
    /// Know Finds the read closed (`mark_read`) or the unread opened
    /// (`mark_unread`), put back by undo (`find_reading`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    finds: Vec<FindId>,
}

fn restore_of(restore: &Value) -> Result<Restore> {
    serde_json::from_value(restore.clone())
        .map_err(|e| RiddleError::invalid(format!("restore data: {e}")))
}

fn dig_of_restore(ctx: &ActionContext, r: &Restore) -> Result<(Dig, Arc<Store>)> {
    let dig = repo::digs::get(&ctx.services.stores.index(), &r.dig_id)?
        .ok_or_else(|| RiddleError::not_found("Dig is gone"))?;
    let store = ctx.services.stores.dig(&dig.id)?;
    Ok((dig, store))
}

fn count_preview(args: &Value, verb: &str) -> Result<Preview> {
    let n = message_ids(args)?.len();
    Ok(Preview {
        summary: format!("{verb} {}", riddle_core::text::plural(n, "message")),
        real_arguments: json!({ "digId": args.get("digId"), "count": n }),
    })
}

fn label_meta(name: &str, description: &str, risk: Risk, floor: Autonomy) -> ActionMeta {
    riddle_actions::meta(name, description)
        .mutating()
        .reversible()
        .projected()
        .risk(risk)
        .confirm(ConfirmationPolicy::InPlaceUndo)
        .autonomy(floor)
        .build()
}

/// One label action's result: what changed, undo to the snapshots.
fn labelled(
    dig: &Dig,
    ids: &[MessageId],
    snapshots: Vec<LabelSnapshot>,
    value_key: &str,
    summary: String,
    undo_label: &str,
) -> Result<ActionResult> {
    let n = snapshots.len();
    let restore = serde_json::to_value(Restore {
        dig_id: dig.id.clone(),
        items: snapshots,
        finds: vec![],
    })?;
    Ok(ActionResult::ok(json!({ value_key: n }), summary)
        .with_affected(message_refs(ids))
        .with_inputs(json!({ "digId": dig.id, "count": ids.len() }))
        .with_undo(restore, undo_label))
}

/// `mark_read`: silent (tier None); opening a message calls it after the
/// dwell, the key calls it on a selection. Undo marks unread again.
pub struct MarkRead;

#[async_trait::async_trait]
impl Action for MarkRead {
    fn meta(&self) -> ActionMeta {
        let mut m = label_meta(
            "mark_read",
            "Mark messages as read",
            Risk::Low,
            Autonomy::Act,
        );
        m.confirmation = ConfirmationPolicy::None;
        m
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, ConfirmationPolicy::None)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        count_preview(args, "Mark read:")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let snaps = apply_labels(ctx, &dig, &store, &ids, &[], &[UNREAD], "read")?;
        let n = snaps.len();
        // A Know Find is done once its mail is read (`find_reading`).
        let done = crate::find_reading::settle_know_finds(ctx, &ids);
        let mut summary = format!("Marked {} read", riddle_core::text::plural(n, "message"));
        if !done.is_empty() {
            summary.push_str(&format!(
                "; {} done",
                riddle_core::text::plural(done.len(), "Know Find")
            ));
        }
        let r = labelled(&dig, &ids, snaps, "marked", summary, "Mark unread again")?;
        Ok(with_finds(r, &done, "findsDone"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[UNREAD], "unread")?;
        let reopened = crate::find_reading::put_finds_back(ctx, &r.finds, true);
        Ok(ActionResult::ok(
            json!({ "unread": n, "findsReopened": reopened }),
            format!(
                "Marked {} unread again",
                riddle_core::text::plural(n, "message")
            ),
        )
        .with_affected(
            r.finds
                .iter()
                .map(|f| EntityRef::new(EntityKind::Find, f))
                .collect(),
        ))
    }
}

/// A label action's result with the Finds it closed or opened: named in the
/// value for the client's toast, among the affected entities so the Finds
/// list refreshes, and in the restore data so undo puts them back.
fn with_finds(mut r: ActionResult, finds: &[Find], key: &str) -> ActionResult {
    if finds.is_empty() {
        return r;
    }
    if let Some(o) = r.value.as_object_mut() {
        o.insert(key.into(), crate::find_reading::finds_value(finds));
    }
    r.affected.extend(
        finds
            .iter()
            .map(|f| EntityRef::new(EntityKind::Find, &f.id)),
    );
    if let UndoInfo::Undoable { restore, .. } = &mut r.undo {
        if let Some(o) = restore.as_object_mut() {
            o.insert(
                "finds".into(),
                json!(finds.iter().map(|f| &f.id).collect::<Vec<_>>()),
            );
        }
    }
    r
}

/// `mark_unread`: the selection unread; undo marks it read again.
pub struct MarkUnread;

#[async_trait::async_trait]
impl Action for MarkUnread {
    fn meta(&self) -> ActionMeta {
        label_meta(
            "mark_unread",
            "Mark messages as unread",
            Risk::Low,
            Autonomy::Act,
        )
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, self.meta().confirmation)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        count_preview(args, "Mark unread:")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let snaps = apply_labels(ctx, &dig, &store, &ids, &[UNREAD], &[], "unread")?;
        let n = snaps.len();
        // Unread is "come back to this": a Know Find reading closed opens again.
        let opened = crate::find_reading::reopen_read_finds(ctx, &ids);
        let mut summary = format!("Marked {} unread", riddle_core::text::plural(n, "message"));
        if !opened.is_empty() {
            summary.push_str(&format!(
                "; {} open again",
                riddle_core::text::plural(opened.len(), "Know Find")
            ));
        }
        let r = labelled(&dig, &ids, snaps, "marked", summary, "Mark read again")?;
        Ok(with_finds(r, &opened, "findsReopened"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[UNREAD], "read")?;
        let closed = crate::find_reading::put_finds_back(ctx, &r.finds, false);
        Ok(ActionResult::ok(
            json!({ "read": n, "findsDone": closed }),
            format!(
                "Marked {} read again",
                riddle_core::text::plural(n, "message")
            ),
        )
        .with_affected(
            r.finds
                .iter()
                .map(|f| EntityRef::new(EntityKind::Find, f))
                .collect(),
        ))
    }
}

/// `star_messages`: `starred: true` stars, `false` unstars. The Priority
/// inbox reads `STARRED` already, so a star shows there at once. Undo puts
/// each message back to the state it had.
pub struct StarMessages;

#[async_trait::async_trait]
impl Action for StarMessages {
    fn meta(&self) -> ActionMeta {
        label_meta(
            "star_messages",
            "Star or unstar messages (Gmail's star)",
            Risk::Low,
            Autonomy::Act,
        )
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, self.meta().confirmation)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        let starred = args
            .get("starred")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        count_preview(args, if starred { "Star" } else { "Unstar" })
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let starred = args
            .get("starred")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| RiddleError::invalid("starred must be true or false"))?;
        let (add, remove): (&[&str], &[&str]) = if starred {
            (&[STARRED], &[])
        } else {
            (&[], &[STARRED])
        };
        let snaps = apply_labels(
            ctx,
            &dig,
            &store,
            &ids,
            add,
            remove,
            if starred { "star" } else { "unstar" },
        )?;
        let n = snaps.len();
        let (key, verb, undo) = if starred {
            ("starred", "Starred", "Unstar")
        } else {
            ("unstarred", "Unstarred", "Star again")
        };
        labelled(
            &dig,
            &ids,
            snaps,
            key,
            format!("{verb} {}", riddle_core::text::plural(n, "message")),
            undo,
        )
        .map(|r| r.with_inputs(json!({ "digId": dig.id, "count": ids.len(), "starred": starred })))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[STARRED], "undo star")?;
        Ok(ActionResult::ok(
            json!({ "restored": n }),
            format!(
                "Put the star back as it was on {}",
                riddle_core::text::plural(n, "message")
            ),
        ))
    }
}

/// `move_to_trash`: Gmail's Trash (`TRASH` on, `INBOX` off), which Gmail
/// keeps for thirty days. Undo untrashes: the labels it had come back. A
/// message whose Gmail copy is gone by then is skipped with the reason.
pub struct MoveToTrash;

#[async_trait::async_trait]
impl Action for MoveToTrash {
    fn meta(&self) -> ActionMeta {
        label_meta(
            "move_to_trash",
            "Move messages to Gmail's Trash",
            Risk::Medium,
            Autonomy::Trusted,
        )
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, self.meta().confirmation)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        count_preview(args, "Move to Gmail's Trash:")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let snaps = apply_labels(ctx, &dig, &store, &ids, &[TRASH], &[INBOX], "trash")?;
        let n = snaps.len();
        rinfo!(
            Category::Actions,
            "trashed {} messages in dig {}",
            n,
            dig.id
        );
        labelled(
            &dig,
            &ids,
            snaps,
            "trashed",
            format!(
                "Moved {} to Gmail's Trash",
                riddle_core::text::plural(n, "message")
            ),
            "Untrash",
        )
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[TRASH, INBOX], "untrash")?;
        Ok(ActionResult::ok(
            json!({ "untrashed": n }),
            format!(
                "Put {} back from Gmail's Trash",
                riddle_core::text::plural(n, "message")
            ),
        ))
    }
}

/// `report_spam`: Contamination in Riddle (the same correction
/// `mark_contamination` records, so the Mesh that decided otherwise is
/// counted against) and Gmail's `SPAM` label through the outbox, so Gmail
/// learns too. Undo retracts both.
pub struct ReportSpam;

#[async_trait::async_trait]
impl Action for ReportSpam {
    fn meta(&self) -> ActionMeta {
        label_meta(
            "report_spam",
            "Report messages as spam: Contamination in Riddle and Spam in Gmail",
            Risk::Medium,
            Autonomy::Trusted,
        )
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, self.meta().confirmation)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        count_preview(args, "Report as spam:")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let contamination = riddle_sift::actions::MarkContamination
            .execute(ctx, args.clone())
            .await?;
        let snaps = apply_labels(ctx, &dig, &store, &ids, &[SPAM], &[INBOX], "spam")?;
        let n = ids.len();
        let contamination_restore = match &contamination.undo {
            UndoInfo::Undoable { restore, .. } => restore.clone(),
            _ => Value::Null,
        };
        rinfo!(
            Category::Actions,
            "reported {} messages as spam in dig {}",
            n,
            dig.id
        );
        let restore = json!({
            "digId": dig.id,
            "items": snaps,
            "contamination": contamination_restore,
        });
        Ok(ActionResult::ok(
            json!({ "reported": n }),
            format!(
                "Reported {} as spam",
                riddle_core::text::plural(n, "message")
            ),
        )
        .with_affected(message_refs(&ids))
        .with_inputs(json!({ "digId": dig.id, "count": n }))
        .with_undo(restore, "Not spam")
        .partial(match contamination.result {
            ActivityResult::Partial { skipped } => skipped,
            _ => vec![],
        }))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[SPAM, INBOX], "not spam")?;
        if let Some(c) = restore.get("contamination").filter(|v| !v.is_null()) {
            riddle_sift::actions::MarkContamination
                .undo(ctx, c.clone())
                .await?;
        }
        Ok(ActionResult::ok(
            json!({ "restored": n }),
            format!(
                "Took back the spam report on {}",
                riddle_core::text::plural(n, "message")
            ),
        ))
    }
}

/// `not_spam`: Gmail's `SPAM` off and `INBOX` on, and the message decided
/// again under the current rules, whoever decided it before: the facts
/// no longer carry Gmail's verdict, so the Contamination gate no longer
/// holds it. Undo puts the label and the earlier decision back.
pub struct NotSpam;

#[async_trait::async_trait]
impl Action for NotSpam {
    fn meta(&self) -> ActionMeta {
        label_meta(
            "not_spam",
            "Not spam: out of Gmail's Spam and decided again",
            Risk::Low,
            Autonomy::Act,
        )
    }
    fn confirmation_for(&self, _ctx: &ActionContext, args: &Value) -> ConfirmationPolicy {
        riddle_actions::bulk_confirmation(args, self.meta().confirmation)
    }
    async fn preview(&self, _ctx: &ActionContext, args: &Value) -> Result<Preview> {
        count_preview(args, "Not spam:")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let ids = message_ids(&args)?;
        let snaps = apply_labels(ctx, &dig, &store, &ids, &[INBOX], &[SPAM], "not spam")?;
        let sent = crate::actions::send_back_to_sift_with(
            &ctx.services,
            ids.iter().map(|id| (dig.id.clone(), id.clone())),
            true,
        )?;
        let n = ids.len();
        let restore = json!({
            "digId": dig.id,
            "items": snaps,
            "messages": sent.restored,
            "finds": sent.finds,
        });
        Ok(ActionResult::ok(
            json!({ "restored": n, "redecided": sent.restored.len() }),
            format!(
                "Not spam: {} out of Gmail's Spam and decided again",
                riddle_core::text::plural(n, "message")
            ),
        )
        .with_affected(message_refs(&ids))
        .with_inputs(json!({ "digId": dig.id, "count": n }))
        .with_undo(restore, "Back to Spam"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let r = restore_of(&restore)?;
        let (dig, store) = dig_of_restore(ctx, &r)?;
        let n = restore_labels(ctx, &dig, &store, &r.items, &[SPAM, INBOX], "spam again")?;
        let put_back = crate::actions::put_back(ctx, &restore)?;
        Ok(ActionResult::ok(
            json!({ "restored": n, "putBack": put_back }),
            format!(
                "Back in Gmail's Spam: {}",
                riddle_core::text::plural(n, "message")
            ),
        ))
    }
}

pub fn actions() -> Vec<Arc<dyn Action>> {
    vec![
        Arc::new(MarkRead),
        Arc::new(MarkUnread),
        Arc::new(StarMessages),
        Arc::new(MoveToTrash),
        Arc::new(ReportSpam),
        Arc::new(NotSpam),
    ]
}
