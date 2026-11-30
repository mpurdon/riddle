//! Mail Actions: drafts, their files, sending now or later, Dig management,
//! and Demo Mode's injection (`docs/COMMANDS.md`). Sending is TwoStep and
//! its preview shows the real recipients from the stored draft, not
//! whatever the caller typed (§58 control 4); with the undo-send delay on,
//! the user's send is scheduled and the delay is the confirmation
//! (`docs/DAILY_DRIVER_PLAN.md` §8), undoable until the job goes. A draft's
//! files are the user's to name by path and an agent's to name by
//! reference only (§11). The provider draft mirror is throttled to one push
//! every thirty seconds because a draft with files uploaded them on every
//! autosave (§6). Archive, restore, label and snooze live in
//! `riddle-projection` because they enqueue provider writes; `refresh_now`
//! lives in `riddle-sync`.

use crate::attachments::{AttachmentSourceHandle, DraftFiles};
use crate::fixture::{FixtureProvider, FixtureSpec};
use crate::provider::{OutgoingMessage, SendProgress};
use crate::registry::ProviderRegistry;
use crate::triggers::RefreshTriggers;
use async_trait::async_trait;
use riddle_actions::{meta, Action, ActionContext, ActionResult, Preview, Services};
use riddle_core::*;
use riddle_errors::{Result, RiddleError};
use riddle_observability::{rinfo, rwarn, Category};
use riddle_store::{repo, Store};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::sync::Arc;

/// Shared argument helpers for every mail-track Action.
pub mod util {
    use super::*;

    pub fn arg<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T> {
        let v = args
            .get(key)
            .ok_or_else(|| RiddleError::invalid(format!("missing argument '{key}'")))?;
        serde_json::from_value(v.clone())
            .map_err(|e| RiddleError::invalid(format!("argument '{key}': {e}")))
    }

    pub fn opt<T: DeserializeOwned>(args: &Value, key: &str) -> Result<Option<T>> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => serde_json::from_value(v.clone())
                .map(Some)
                .map_err(|e| RiddleError::invalid(format!("argument '{key}': {e}"))),
        }
    }

    /// The Dig named in the args (or the invocation) and its store.
    pub fn dig_and_store(ctx: &ActionContext, args: &Value) -> Result<(Dig, Arc<Store>)> {
        let dig_id: DigId = match opt::<DigId>(args, "digId")? {
            Some(d) => d,
            None => ctx
                .dig_id
                .clone()
                .ok_or_else(|| RiddleError::invalid("missing argument 'digId'"))?,
        };
        let dig = repo::digs::get(&ctx.services.stores.index(), &dig_id)?
            .ok_or_else(|| RiddleError::not_found(format!("no Dig {dig_id}")))?;
        let store = ctx.services.stores.dig(&dig.id)?;
        Ok((dig, store))
    }

    pub fn message_ids(args: &Value) -> Result<Vec<MessageId>> {
        let ids: Vec<MessageId> = arg(args, "messageIds")?;
        if ids.is_empty() {
            return Err(RiddleError::invalid("messageIds is empty"));
        }
        Ok(ids)
    }

    pub fn message_refs(ids: &[MessageId]) -> Vec<EntityRef> {
        ids.iter()
            .map(|m| EntityRef::new(EntityKind::Message, m))
            .collect()
    }
}

use util::*;

fn drafts_meta(name: &str, description: &str) -> ActionMeta {
    meta(name, description)
        .mutating()
        .reversible()
        .risk(Risk::Low)
        .autonomy(Autonomy::Act)
        .build()
}

/// Turn a stored Draft into what the provider sends, resolving the reply
/// headers from the store but not the attachment bytes (`outgoing_from_draft`
/// does both). The From is the draft's alias when it names one (checked
/// against the Dig: an address that is not the account's is refused as
/// `invalid`), else the primary with the profile's name; the HTML part goes
/// unless the draft is plain text.
pub fn outgoing_without_attachments(
    index: &Store,
    dig: &Dig,
    store: &Store,
    d: &Draft,
) -> Result<OutgoingMessage> {
    crate::compose::check_from(dig, d.from.as_ref())?;
    let profile = repo::user_profile::get(index)?;
    let from = match &d.from {
        Some(a) => Address::new(
            a.email.clone(),
            a.name
                .as_deref()
                .or_else(|| {
                    dig.aliases
                        .iter()
                        .find(|x| x.email.eq_ignore_ascii_case(&a.email))
                        .and_then(|x| x.name.as_deref())
                })
                .or(profile.name.as_deref()),
        ),
        None => Address::new(dig.email.clone(), profile.name.as_deref()),
    };
    let mut out = OutgoingMessage {
        from,
        to: d.to.clone(),
        cc: d.cc.clone(),
        bcc: d.bcc.clone(),
        subject: d.subject.clone(),
        body_text: d.body_text.clone(),
        body_html: if d.plain_text {
            None
        } else {
            d.body_html.clone()
        },
        thread_provider_id: d.thread_id.as_ref().map(|t| t.provider_id().to_string()),
        in_reply_to: None,
        references: vec![],
        attachments: vec![],
    };
    if let Some(parent_id) = &d.in_reply_to {
        if let Some(parent) = repo::messages::get(store, &dig.id, parent_id)? {
            out.in_reply_to = parent.headers.message_id.clone();
            out.references = parent
                .headers
                .references
                .iter()
                .cloned()
                .chain(parent.headers.message_id.clone())
                .collect();
            out.thread_provider_id
                .get_or_insert_with(|| parent.thread_id.provider_id().to_string());
        }
    }
    Ok(out)
}

/// The whole outgoing message: headers, body and every attachment's bytes.
/// `Local` bytes come from the draft files, `Forwarded` ones through the
/// `AttachmentSource` the app registered (its received-attachment cache,
/// so a forwarded file is fetched once however many times the draft is
/// mirrored and then sent).
pub async fn outgoing_from_draft(
    services: &Services,
    dig: &Dig,
    store: &Store,
    d: &Draft,
) -> Result<OutgoingMessage> {
    let mut out = outgoing_without_attachments(&services.stores.index(), dig, store, d)?;
    if !d.attachments.is_empty() {
        let files = services.require::<DraftFiles>()?;
        let source = services.get::<AttachmentSourceHandle>();
        out.attachments =
            crate::attachments::resolve(&files, source.as_ref().map(|s| s.0.as_ref()), dig, d)
                .await?;
    }
    Ok(out)
}

/// The provider draft mirror is pushed at most this often while the person
/// types; a save inside the window updates the store and marks the draft
/// dirty. A draft with files would otherwise upload them on every autosave.
pub const MIRROR_EVERY: chrono::Duration = chrono::Duration::seconds(30);

/// Dig-store keys (`sync_state`) the mirror and the schedule keep per draft.
mod keys {
    pub fn mirrored_at(id: &str) -> String {
        format!("draft_mirrored_at:{id}")
    }
    pub fn dirty(id: &str) -> String {
        format!("draft_mirror_dirty:{id}")
    }
    /// When a scheduled draft went, for an undo that comes too late.
    pub fn sent_at(id: &str) -> String {
        format!("draft_sent_at:{id}")
    }
    /// The Activity that scheduled the send, for the job's provenance.
    pub fn scheduled_by(id: &str) -> String {
        format!("draft_scheduled_by:{id}")
    }
}

fn mirror_is_dirty(store: &Store, id: &str) -> bool {
    repo::sync_state::get(store, &keys::dirty(id))
        .ok()
        .flatten()
        .is_some()
}

fn forget_draft_keys(store: &Store, id: &str) {
    for k in [
        keys::mirrored_at(id),
        keys::dirty(id),
        keys::scheduled_by(id),
    ] {
        if let Err(e) = repo::sync_state::clear(store, &k) {
            riddle_observability::swallowed!(
                Category::Actions,
                "draft_keys",
                e,
                "draft {} bookkeeping not cleared",
                id
            );
        }
    }
}

/// Push the draft to the provider's drafts when `force`, when it has no
/// provider copy yet, or when the last push is `MIRROR_EVERY` ago;
/// otherwise mark it dirty for the next save. A provider that is away
/// (transient, sign-in, a copy it no longer has) keeps the draft local and
/// dirty; anything else is the caller's error. Attachment bytes that
/// cannot be resolved right now are treated the same way: the mirror is a
/// convenience, the send is where a missing file is an error.
async fn mirror_draft(
    ctx: &ActionContext,
    dig: &Dig,
    store: &Store,
    draft: &mut Draft,
    force: bool,
) -> Result<()> {
    let now = ctx.services.clock.now();
    let last = repo::sync_state::get(store, &keys::mirrored_at(&draft.id))?
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
        .map(|t| t.with_timezone(&chrono::Utc));
    let due = force || draft.provider_id.is_none() || last.is_none_or(|t| now - t >= MIRROR_EVERY);
    if !due {
        repo::sync_state::set(store, &keys::dirty(&draft.id), "1")?;
        return Ok(());
    }
    let registry = ctx.services.require::<ProviderRegistry>()?;
    let provider = registry.provider_for(dig)?;
    let outgoing = match outgoing_from_draft(&ctx.services, dig, store, draft).await {
        Ok(o) => o,
        Err(e) if e.kind.is_transient() || e.kind == riddle_errors::ErrorKind::NotFound => {
            rwarn!(
                Category::Actions,
                "draft {} not mirrored; attachments unresolved: {}",
                draft.id,
                e.kind.as_str()
            );
            repo::sync_state::set(store, &keys::dirty(&draft.id), "1")?;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let result = match &draft.provider_id {
        Some(pid) => provider.update_draft(pid, &outgoing).await,
        None => provider.create_draft(&outgoing).await,
    };
    match result {
        Ok(pid) => {
            draft.provider_id = Some(pid);
            repo::sync_state::set(store, &keys::mirrored_at(&draft.id), &now.to_rfc3339())?;
            repo::sync_state::clear(store, &keys::dirty(&draft.id))?;
            Ok(())
        }
        Err(e)
            if e.kind.is_transient()
                || e.kind == riddle_errors::ErrorKind::ProviderAuth
                || e.kind == riddle_errors::ErrorKind::NotFound =>
        {
            // The draft still exists locally; the provider copy follows on
            // the next save. A copy the provider lost is made afresh then.
            if e.kind == riddle_errors::ErrorKind::NotFound {
                draft.provider_id = None;
            }
            rwarn!(
                Category::Actions,
                "draft {} kept locally; provider draft failed: {}",
                draft.id,
                e.kind.as_str()
            );
            repo::sync_state::set(store, &keys::dirty(&draft.id), "1")?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// What a provider send came back with, for the Activity row.
#[derive(Debug, Clone)]
pub struct SendOutcome {
    pub message_id: MessageId,
    pub thread_provider_id: String,
    pub subject: String,
    pub recipients: usize,
    pub attachments: usize,
}

/// The send itself, shared by `send_message` now and the `SendScheduled`
/// job later: the draft is mirrored first when it is dirty (the provider's
/// copy is the truth of what went out), sent as the provider draft when
/// one exists and raw otherwise, then the row and its files go, the sent
/// copy is cached so Thread State updates before the next poll, and
/// `MessagesChanged` is announced.
pub async fn send_now(
    services: &Services,
    ctx: &ActionContext,
    dig: &Dig,
    store: &Store,
    mut draft: Draft,
    progress: Option<SendProgress<'_>>,
) -> Result<SendOutcome> {
    let outgoing = outgoing_from_draft(services, dig, store, &draft).await?;
    if outgoing.recipients().is_empty() {
        return Err(RiddleError::invalid("the draft has no recipients"));
    }
    crate::attachments::check_total(&draft, 0)?;
    let registry = services.require::<ProviderRegistry>()?;
    let provider = registry.provider_for(dig)?;
    if draft.provider_id.is_none() || mirror_is_dirty(store, &draft.id) {
        mirror_draft(ctx, dig, store, &mut draft, true).await?;
    }
    let none = |_: u64, _: u64| {};
    let progress: SendProgress<'_> = progress.unwrap_or(&none);
    let sent = match &draft.provider_id {
        Some(pid) => match provider.send_draft(pid).await {
            Ok(s) => s,
            Err(e) if e.kind == riddle_errors::ErrorKind::NotFound => {
                provider.send_with_progress(&outgoing, progress).await?
            }
            Err(e) => return Err(e),
        },
        None => provider.send_with_progress(&outgoing, progress).await?,
    };
    rinfo!(
        Category::Actions,
        "sent message {} in dig {} to {} recipients with {} attachments ({} bytes)",
        sent.provider_id,
        dig.id,
        outgoing.recipients().len(),
        outgoing.attachments.len(),
        outgoing.attachment_bytes()
    );
    repo::drafts::remove(store, &draft.id)?;
    forget_draft_keys(store, &draft.id);
    if let Err(e) = repo::sync_state::set(
        store,
        &keys::sent_at(&draft.id),
        &services.clock.now().to_rfc3339(),
    ) {
        riddle_observability::swallowed!(
            Category::Actions,
            "draft_sent_at",
            e,
            "sent time of draft {} not recorded",
            draft.id
        );
    }
    if let Some(files) = services.get::<DraftFiles>() {
        if let Err(e) = files.remove_draft(&draft.id) {
            riddle_observability::swallowed!(
                Category::Actions,
                "draft_files_remove",
                e,
                "files of sent draft {} not removed",
                draft.id
            );
        }
    }
    // Best effort: bring the sent copy in now so Thread State updates
    // before the next poll. Sync will reconcile it anyway.
    let message_id = MessageId::for_provider(&dig.id, &sent.provider_id);
    if let Ok(m) = provider
        .get_message(&sent.provider_id, crate::provider::Detail::Full)
        .await
    {
        if let Err(e) = repo::messages::upsert(store, &m) {
            riddle_observability::swallowed!(
                Category::Actions,
                "sent_message_cache",
                e,
                "sent message {} not cached",
                message_id
            );
        } else {
            services.emit(RiddleEvent::MessagesChanged {
                dig_id: dig.id.clone(),
                count: 1,
            });
        }
    }
    Ok(SendOutcome {
        message_id,
        thread_provider_id: sent.thread_provider_id,
        subject: draft.subject,
        recipients: outgoing.recipients().len(),
        attachments: outgoing.attachments.len(),
    })
}

/// The job payload a scheduled send carries; also its dedupe key, so
/// `cancel_send` finds the job again.
pub fn scheduled_payload(dig_id: &DigId, draft_id: &str) -> Value {
    json!({ "digId": dig_id, "draftId": draft_id })
}

/// A moment as the person reads it, in the profile's zone: "14:02" today,
/// "Tue 09:00" within the week, "3 Nov 09:00" beyond.
pub fn when_phrase(services: &Services, at: &chrono::DateTime<chrono::Utc>) -> String {
    let zone = repo::user_profile::get(&services.stores.index())
        .ok()
        .and_then(|p| p.timezone);
    let tz = riddle_core::user_zone(zone.as_deref());
    let local = at.with_timezone(&tz);
    let now = services.clock.now().with_timezone(&tz);
    if local.date_naive() == now.date_naive() {
        local.format("%H:%M").to_string()
    } else if (local.date_naive() - now.date_naive()).num_days().abs() < 7 {
        local.format("%a %H:%M").to_string()
    } else {
        local.format("%-d %b %H:%M").to_string()
    }
}

fn get_draft(store: &Store, id: &str) -> Result<Draft> {
    repo::drafts::get(store, id)?.ok_or_else(|| RiddleError::not_found(format!("no draft {id}")))
}

pub struct CreateDraft;
#[async_trait]
impl Action for CreateDraft {
    fn meta(&self) -> ActionMeta {
        drafts_meta("create_draft", "Create a draft")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let mut draft: Draft = arg(&args, "draft")?;
        if draft.id.is_empty() {
            draft.id = uuid::Uuid::now_v7().to_string();
        }
        draft.dig_id = dig.id.clone();
        draft.updated_at = ctx.services.clock.now();
        // A draft is created open: a schedule comes from `send_message`.
        draft.send_at = None;
        draft.sending = false;
        // A forward carries the original's files by reference; a local
        // path on a new draft is the user's composer only (§11).
        check_sources(ctx, &draft.attachments)?;
        crate::attachments::check_total(&draft, 0)?;
        // The caller's words only; the quote, the signature and the plain
        // part are Rust's (`compose::assemble_draft`).
        let mut draft = crate::compose::assemble_draft(&dig, &store, draft)?;
        mirror_draft(ctx, &dig, &store, &mut draft, true).await?;
        repo::drafts::upsert(&store, &draft)?;
        Ok(
            ActionResult::ok(serde_json::to_value(&draft)?, "Created a draft")
                .with_affected(vec![EntityRef::new(EntityKind::Draft, &draft.id)])
                .with_inputs(json!({"digId": dig.id, "draftId": draft.id, "attachments": draft.attachments.len()}))
                .with_undo(
                    json!({"digId": dig.id, "draftId": draft.id}),
                    "Delete draft",
                ),
        )
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        DeleteDraft.execute(ctx, restore).await
    }
}

/// A `Local` source on a draft or an attachment is the user's alone: an
/// agent names files by reference to mail it read (`docs/DAILY_DRIVER_PLAN.md`
/// §11). Checked before anything is stored or any pending row written.
fn check_sources(ctx: &ActionContext, attachments: &[DraftAttachment]) -> Result<()> {
    let user = matches!(ctx.principal, Principal::User | Principal::Cli);
    if !user
        && attachments
            .iter()
            .any(|a| matches!(a.source, DraftAttachmentSource::Local { .. }))
    {
        return Err(RiddleError::invalid(
            "a local file path is accepted from you only; an agent attaches by reference (source.kind \"forwarded\" with messageId and attachmentId)",
        ));
    }
    Ok(())
}

pub struct UpdateDraft;
#[async_trait]
impl Action for UpdateDraft {
    fn meta(&self) -> ActionMeta {
        drafts_meta("update_draft", "Update a draft")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let mut draft: Draft = arg(&args, "draft")?;
        let previous = get_draft(&store, &draft.id)?;
        if previous.send_at.is_some() {
            return Err(RiddleError::invalid(
                "the draft is scheduled to send; cancel the send to edit it",
            ));
        }
        draft.dig_id = dig.id.clone();
        draft.provider_id = draft.provider_id.or(previous.provider_id.clone());
        draft.updated_at = ctx.services.clock.now();
        draft.send_at = None;
        draft.sending = false;
        // Attachments change through their own Actions; a stale copy of
        // the draft from the composer must not drop one.
        draft.attachments = previous.attachments.clone();
        let mut draft = crate::compose::assemble_draft(&dig, &store, draft)?;
        mirror_draft(ctx, &dig, &store, &mut draft, false).await?;
        repo::drafts::upsert(&store, &draft)?;
        Ok(
            ActionResult::ok(serde_json::to_value(&draft)?, "Updated a draft")
                .with_affected(vec![EntityRef::new(EntityKind::Draft, &draft.id)])
                .with_inputs(json!({"digId": dig.id, "draftId": draft.id}))
                .with_undo(
                    json!({"digId": dig.id, "draft": previous}),
                    "Restore previous draft",
                ),
        )
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        self.execute(ctx, restore).await
    }
}

pub struct DeleteDraft;
#[async_trait]
impl Action for DeleteDraft {
    fn meta(&self) -> ActionMeta {
        drafts_meta("delete_draft", "Delete a draft")
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let id: String = arg(&args, "draftId")?;
        let draft = get_draft(&store, &id)?;
        if draft.send_at.is_some() {
            cancel_scheduled_job(ctx, &dig, &id);
        }
        if let Some(pid) = &draft.provider_id {
            let registry = ctx.services.require::<ProviderRegistry>()?;
            if let Err(e) = registry.provider_for(&dig)?.delete_draft(pid).await {
                riddle_observability::swallowed!(
                    Category::Actions,
                    "provider_draft_delete",
                    e,
                    "provider draft for {} not deleted",
                    id
                );
            }
        }
        repo::drafts::remove(&store, &id)?;
        forget_draft_keys(&store, &id);
        if let Some(files) = ctx.services.get::<DraftFiles>() {
            if let Err(e) = files.remove_draft(&id) {
                riddle_observability::swallowed!(
                    Category::Actions,
                    "draft_files_remove",
                    e,
                    "files of deleted draft {} not removed",
                    id
                );
            }
        }
        // The files went with the directory, so the restored draft keeps
        // only what can still be resolved: the forwarded references.
        let restorable = Draft {
            provider_id: None,
            send_at: None,
            sending: false,
            attachments: draft
                .attachments
                .iter()
                .filter(|a| matches!(a.source, DraftAttachmentSource::Forwarded { .. }))
                .cloned()
                .collect(),
            ..draft
        };
        Ok(
            ActionResult::ok(json!({"deleted": true}), "Deleted a draft")
                .with_affected(vec![EntityRef::new(EntityKind::Draft, &id)])
                .with_inputs(json!({"digId": dig.id, "draftId": id}))
                .with_undo(
                    json!({"digId": dig.id, "draft": restorable}),
                    "Restore draft",
                ),
        )
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        CreateDraft.execute(ctx, restore).await
    }
}

/// The `source` argument of `add_draft_attachment`, parsed by hand so both
/// spellings the clients use (`messageId`, `message_id`) are read.
fn parse_source(args: &Value) -> Result<DraftAttachmentSource> {
    let src = args
        .get("source")
        .filter(|v| v.is_object())
        .ok_or_else(|| RiddleError::invalid("missing argument 'source'"))?;
    let kind = src.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let field = |a: &str, b: &str| -> Option<String> {
        src.get(a)
            .or_else(|| src.get(b))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty())
    };
    match kind {
        "local" => Ok(DraftAttachmentSource::Local {
            path: field("path", "path")
                .ok_or_else(|| RiddleError::invalid("source.path is required for a local file"))?,
        }),
        "forwarded" => Ok(DraftAttachmentSource::Forwarded {
            message_id: MessageId::from(
                field("messageId", "message_id")
                    .ok_or_else(|| RiddleError::invalid("source.messageId is required"))?,
            ),
            attachment_id: field("attachmentId", "attachment_id")
                .ok_or_else(|| RiddleError::invalid("source.attachmentId is required"))?,
        }),
        _ => Err(RiddleError::invalid(
            "source.kind must be \"local\" or \"forwarded\"",
        )),
    }
}

/// The principal check for `add_draft_attachment`, first in `preview` and
/// in `execute`: a path from an agent is refused before a pending row
/// could store it. (`confirmation_for` cannot refuse; the runtime calls
/// `preview` before it writes the pending row, so this is early enough.)
fn check_add_args(ctx: &ActionContext, args: &Value) -> Result<DraftAttachmentSource> {
    let source = parse_source(args)?;
    if matches!(source, DraftAttachmentSource::Local { .. })
        && !matches!(ctx.principal, Principal::User | Principal::Cli)
    {
        return Err(RiddleError::invalid(
            "a local file path is accepted from you only; an agent attaches by reference (source.kind \"forwarded\" with messageId and attachmentId)",
        ));
    }
    Ok(source)
}

/// Attach a file to a draft: a local path (the user's composer or the
/// CLI) copied into the draft files now, or a reference to an attachment
/// of a message in the store (any principal), fetched when the draft is
/// sent. `inline` marks an image the body references by `cid:`.
pub struct AddDraftAttachment;
#[async_trait]
impl Action for AddDraftAttachment {
    fn meta(&self) -> ActionMeta {
        meta("add_draft_attachment", "Attach a file to a draft")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .confirm(ConfirmationPolicy::InPlaceUndo)
            .autonomy(Autonomy::Act)
            .build()
    }
    async fn preview(&self, ctx: &ActionContext, args: &Value) -> Result<Preview> {
        let source = check_add_args(ctx, args)?;
        let (dig, _) = dig_and_store(ctx, args)?;
        let id: String = arg(args, "draftId")?;
        let what = match &source {
            DraftAttachmentSource::Local { .. } => "a file".to_string(),
            DraftAttachmentSource::Forwarded { message_id, .. } => {
                format!("an attachment of message {message_id}")
            }
        };
        Ok(Preview {
            summary: format!("Attach {what} to the draft"),
            real_arguments: json!({"digId": dig.id, "draftId": id, "source": source}),
        })
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let source = check_add_args(ctx, &args)?;
        let (dig, store) = dig_and_store(ctx, &args)?;
        let draft_id: String = arg(&args, "draftId")?;
        let mut draft = get_draft(&store, &draft_id)?;
        if draft.send_at.is_some() {
            return Err(RiddleError::invalid(
                "the draft is scheduled to send; cancel the send to change it",
            ));
        }
        let inline: bool = opt(&args, "inline")?.unwrap_or(false);
        let given_name: Option<String> = opt(&args, "filename")?;
        let given_mime: Option<String> = opt(&args, "mimeType")?;
        let id = uuid::Uuid::now_v7().to_string();
        let files = ctx.services.require::<DraftFiles>()?;
        let attachment = match &source {
            DraftAttachmentSource::Local { path } => {
                let p = std::path::Path::new(path);
                let meta = std::fs::metadata(p).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        RiddleError::not_found("no file at that path")
                    } else {
                        RiddleError::invalid(format!("the file cannot be read: {e}"))
                    }
                })?;
                if !meta.is_file() {
                    return Err(RiddleError::invalid("that path is not a file"));
                }
                crate::attachments::check_total(&draft, meta.len())?;
                let filename = given_name.unwrap_or_else(|| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "attachment".into())
                });
                let mime_type = given_mime
                    .unwrap_or_else(|| crate::attachments::guess_mime(&filename).to_string());
                let size_bytes = files.store_file(&draft_id, &id, p)?;
                DraftAttachment {
                    id: id.clone(),
                    inline_cid: inline.then(|| format!("{id}@riddle")),
                    filename,
                    mime_type,
                    size_bytes,
                    source: source.clone(),
                }
            }
            DraftAttachmentSource::Forwarded {
                message_id,
                attachment_id,
            } => {
                let m = repo::messages::get(&store, &dig.id, message_id)?
                    .ok_or_else(|| RiddleError::not_found(format!("message {message_id}")))?;
                let meta = m
                    .attachments
                    .iter()
                    .find(|a| a.provider_id.as_deref() == Some(attachment_id.as_str()))
                    .ok_or_else(|| {
                        RiddleError::not_found(format!(
                            "message {message_id} has no attachment {attachment_id}"
                        ))
                    })?;
                crate::attachments::check_total(&draft, meta.size_bytes)?;
                DraftAttachment {
                    id: id.clone(),
                    inline_cid: inline.then(|| {
                        meta.content_id
                            .clone()
                            .unwrap_or_else(|| format!("{id}@riddle"))
                    }),
                    filename: given_name.unwrap_or_else(|| meta.filename.clone()),
                    mime_type: given_mime.unwrap_or_else(|| meta.mime_type.clone()),
                    size_bytes: meta.size_bytes,
                    source: source.clone(),
                }
            }
        };
        let size = attachment.size_bytes;
        let filename = attachment.filename.clone();
        draft.attachments.push(attachment.clone());
        draft.updated_at = ctx.services.clock.now();
        mirror_draft(ctx, &dig, &store, &mut draft, false).await?;
        repo::drafts::upsert(&store, &draft)?;
        rinfo!(
            Category::Actions,
            "draft {} attachment {} added ({}, {} bytes)",
            draft_id,
            id,
            match source {
                DraftAttachmentSource::Local { .. } => "local",
                DraftAttachmentSource::Forwarded { .. } => "forwarded",
            },
            size
        );
        Ok(ActionResult::ok(
            json!({"draft": draft, "attachment": attachment}),
            format!(
                "Attached {filename} ({})",
                crate::attachments::human_bytes(size)
            ),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &draft_id)])
        .with_inputs(
            json!({"digId": dig.id, "draftId": draft_id, "attachmentId": id, "sizeBytes": size}),
        )
        .with_undo(
            json!({"digId": dig.id, "draftId": draft_id, "attachmentId": id}),
            "Remove it again",
        ))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        RemoveDraftAttachment.execute(ctx, restore).await
    }
}

/// Take a file off a draft. A local file's bytes stay in the draft files
/// until the draft is sent or deleted, so Undo can put it back without a
/// second copy; the sweep at boot and the send clear them.
pub struct RemoveDraftAttachment;
#[async_trait]
impl Action for RemoveDraftAttachment {
    fn meta(&self) -> ActionMeta {
        meta("remove_draft_attachment", "Remove a file from a draft")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .confirm(ConfirmationPolicy::InPlaceUndo)
            .autonomy(Autonomy::Act)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let draft_id: String = arg(&args, "draftId")?;
        let attachment_id: String = arg(&args, "attachmentId")?;
        let mut draft = get_draft(&store, &draft_id)?;
        if draft.send_at.is_some() {
            return Err(RiddleError::invalid(
                "the draft is scheduled to send; cancel the send to change it",
            ));
        }
        let removed = crate::attachments::find(&draft, &attachment_id)
            .cloned()
            .ok_or_else(|| {
                RiddleError::not_found(format!("the draft has no attachment {attachment_id}"))
            })?;
        draft.attachments.retain(|a| a.id != attachment_id);
        draft.updated_at = ctx.services.clock.now();
        mirror_draft(ctx, &dig, &store, &mut draft, false).await?;
        repo::drafts::upsert(&store, &draft)?;
        rinfo!(
            Category::Actions,
            "draft {} attachment {} removed",
            draft_id,
            attachment_id
        );
        Ok(ActionResult::ok(
            json!({"draft": draft, "attachment": removed}),
            format!("Removed {} from the draft", removed.filename),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &draft_id)])
        .with_inputs(json!({"digId": dig.id, "draftId": draft_id, "attachmentId": attachment_id}))
        .with_undo(
            json!({"digId": dig.id, "draftId": draft_id, "attachment": removed}),
            "Attach it again",
        ))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &restore)?;
        let draft_id: String = arg(&restore, "draftId")?;
        let attachment: DraftAttachment = arg(&restore, "attachment")?;
        let mut draft = get_draft(&store, &draft_id)?;
        if crate::attachments::find(&draft, &attachment.id).is_some() {
            return Ok(ActionResult::ok(
                serde_json::to_value(&draft)?,
                "The file is already on the draft",
            ));
        }
        if matches!(attachment.source, DraftAttachmentSource::Local { .. }) {
            let files = ctx.services.require::<DraftFiles>()?;
            if !files.path(&draft_id, &attachment.id).is_file() {
                return Err(RiddleError::invalid(
                    "the file is no longer in the draft store; attach it again",
                ));
            }
        }
        crate::attachments::check_total(&draft, attachment.size_bytes)?;
        let filename = attachment.filename.clone();
        draft.attachments.push(attachment);
        draft.updated_at = ctx.services.clock.now();
        mirror_draft(ctx, &dig, &store, &mut draft, false).await?;
        repo::drafts::upsert(&store, &draft)?;
        Ok(ActionResult::ok(
            serde_json::to_value(&draft)?,
            format!("Attached {filename} again"),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &draft_id)])
        .with_inputs(json!({"digId": dig.id, "draftId": draft_id})))
    }
}

/// The undo-send delay from the settings, in seconds; 0 when off or when
/// no settings store is registered (a bare runtime in tests).
fn undo_send_seconds(ctx: &ActionContext) -> u32 {
    ctx.services
        .get::<riddle_settings::SettingsStore>()
        .map(|s| s.settings().compose.undo_send_seconds)
        .unwrap_or(0)
}

/// Queue the durable send job for `send_at` and remember the Activity that
/// scheduled it. Without a job queue (a bare runtime) the draft is marked
/// and nothing sends: the app registers the queue at boot.
fn schedule_job(
    ctx: &ActionContext,
    dig: &Dig,
    store: &Store,
    draft_id: &str,
    send_at: chrono::DateTime<chrono::Utc>,
) -> Result<Option<JobId>> {
    if let Err(e) = repo::sync_state::set(
        store,
        &keys::scheduled_by(draft_id),
        ctx.activity_id.as_str(),
    ) {
        riddle_observability::swallowed!(
            Category::Actions,
            "draft_scheduled_by",
            e,
            "scheduling activity of draft {} not recorded",
            draft_id
        );
    }
    let Some(queue) = ctx.services.get::<riddle_jobs::JobQueue>() else {
        rwarn!(
            Category::Actions,
            "no job queue: draft {} marked scheduled but nothing will send it",
            draft_id
        );
        return Ok(None);
    };
    let id = queue.enqueue(
        riddle_jobs::JobSpec::new(JobKind::SendScheduled, "Scheduled send")
            .dig(dig.id.clone())
            .payload(scheduled_payload(&dig.id, draft_id))
            .due_at(send_at),
    )?;
    Ok(Some(id))
}

/// Cancel the queued job of a scheduled draft, if it is still queued.
/// Bookkeeping: a job already running or gone is logged, not an error; the
/// draft row says whether the send happened.
fn cancel_scheduled_job(ctx: &ActionContext, dig: &Dig, draft_id: &str) {
    let Some(queue) = ctx.services.get::<riddle_jobs::JobQueue>() else {
        return;
    };
    if let Some(job) = queue.find_active(
        JobKind::SendScheduled,
        Some(&dig.id),
        &scheduled_payload(&dig.id, draft_id),
    ) {
        if let Err(e) = queue.cancel(&job.id) {
            rwarn!(
                Category::Actions,
                "scheduled send job {} for draft {} not cancelled: {}",
                job.id,
                draft_id,
                e.kind.as_str()
            );
        }
    }
}

/// Send a draft: now, or at `sendAt`, or after the undo-send delay for
/// the user (`docs/DAILY_DRIVER_PLAN.md` §8). With a delay on, the delay is
/// the confirmation: the Action is `InPlaceUndo` for the user and the
/// Activity is undoable while the draft waits; `undo` is `cancel_send`.
/// Everyone else (the Director, the CLI, the user with the delay off)
/// gets the two-step confirmation whose preview shows the real
/// recipients from the stored draft, not whatever the caller typed (§58
/// control 4). The egress gate applies unchanged: an agent that read
/// untrusted content needs approval with or without `sendAt`.
pub struct SendMessage;

impl SendMessage {
    /// When the send is to happen, or `None` for now.
    fn send_time(
        ctx: &ActionContext,
        args: &Value,
    ) -> Result<(Option<chrono::DateTime<chrono::Utc>>, u32)> {
        let now = ctx.services.clock.now();
        let delay = if ctx.principal.is_user() {
            undo_send_seconds(ctx)
        } else {
            0
        };
        let at = riddle_core::future_timestamp(args, "sendAt", now)?
            .or_else(|| (delay > 0).then(|| now + chrono::Duration::seconds(delay as i64)));
        Ok((at, delay))
    }
}

#[async_trait]
impl Action for SendMessage {
    fn meta(&self) -> ActionMeta {
        meta("send_message", "Send a draft")
            .mutating()
            .reversible()
            .external()
            .risk(Risk::High)
            .confirm(ConfirmationPolicy::TwoStep)
            .autonomy(Autonomy::Trusted)
            .egress()
            .build()
    }
    fn confirmation_for(&self, ctx: &ActionContext, _args: &Value) -> ConfirmationPolicy {
        if ctx.principal.is_user() && undo_send_seconds(ctx) > 0 {
            ConfirmationPolicy::InPlaceUndo
        } else {
            ConfirmationPolicy::TwoStep
        }
    }
    async fn preview(&self, ctx: &ActionContext, args: &Value) -> Result<Preview> {
        let (dig, store) = dig_and_store(ctx, args)?;
        let id: String = arg(args, "draftId")?;
        let draft = get_draft(&store, &id)?;
        let outgoing =
            outgoing_without_attachments(&ctx.services.stores.index(), &dig, &store, &draft)?;
        if outgoing.recipients().is_empty() {
            return Err(RiddleError::invalid("the draft has no recipients"));
        }
        let (at, _) = Self::send_time(ctx, args)?;
        let names = |v: &[Address]| v.iter().map(|a| a.email.clone()).collect::<Vec<_>>();
        let recipients = outgoing
            .recipients()
            .iter()
            .map(|a| a.email.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let summary = match args.get("sendAt").filter(|v| !v.is_null()).and(at) {
            Some(t) => format!(
                "Send \"{}\" to {recipients} at {}",
                draft.subject,
                when_phrase(&ctx.services, &t)
            ),
            None => format!("Send \"{}\" to {recipients}", draft.subject),
        };
        Ok(Preview {
            summary,
            real_arguments: json!({
                "digId": dig.id, "draftId": id, "from": outgoing.from.email,
                "to": names(&outgoing.to), "cc": names(&outgoing.cc), "bcc": names(&outgoing.bcc),
                "subject": outgoing.subject, "replyTo": outgoing.in_reply_to,
                "sendAt": at, "attachments": draft.attachments.len(),
            }),
        })
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let id: String = arg(&args, "draftId")?;
        let mut draft = get_draft(&store, &id)?;
        if let Some(at) = draft.send_at {
            return Err(RiddleError::invalid(format!(
                "the draft is already scheduled to send at {}",
                when_phrase(&ctx.services, &at)
            )));
        }
        let (at, delay) = Self::send_time(ctx, &args)?;
        let Some(at) = at else {
            let out = send_now(&ctx.services, ctx, &dig, &store, draft, None).await?;
            let mut r = ActionResult::ok(
                json!({"messageId": out.message_id, "threadProviderId": out.thread_provider_id}),
                format!("Sent \"{}\"", out.subject),
            )
            .with_affected(vec![
                EntityRef::new(EntityKind::Message, &out.message_id),
                EntityRef::new(EntityKind::Draft, &id),
            ])
            .with_inputs(
                json!({"digId": dig.id, "draftId": id, "recipients": out.recipients, "attachments": out.attachments}),
            );
            r.undo = UndoInfo::NotUndoable {
                reason: "a sent message cannot be recalled".into(),
            };
            return Ok(r);
        };
        // Scheduled: the recipients and the From are checked now, so the
        // job never finds a draft that cannot go.
        let outgoing =
            outgoing_without_attachments(&ctx.services.stores.index(), &dig, &store, &draft)?;
        if outgoing.recipients().is_empty() {
            return Err(RiddleError::invalid("the draft has no recipients"));
        }
        crate::attachments::check_total(&draft, 0)?;
        draft.send_at = Some(at);
        draft.sending = true;
        draft.updated_at = ctx.services.clock.now();
        repo::drafts::upsert(&store, &draft)?;
        let job_id = schedule_job(ctx, &dig, &store, &id, at)?;
        let explicit = args.get("sendAt").is_some_and(|v| !v.is_null());
        let summary = if explicit || delay == 0 {
            format!("Scheduled for {}", when_phrase(&ctx.services, &at))
        } else {
            format!("Sending in {delay} s")
        };
        rinfo!(
            Category::Actions,
            "draft {} in dig {} scheduled to send at {} (job {:?})",
            id,
            dig.id,
            at.to_rfc3339(),
            job_id
        );
        Ok(ActionResult::ok(
            json!({"scheduled": true, "sendAt": at, "draftId": id, "jobId": job_id}),
            summary,
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &id)])
        .with_inputs(
            json!({"digId": dig.id, "draftId": id, "recipients": outgoing.recipients().len(), "sendAt": at}),
        )
        .with_undo(json!({"digId": dig.id, "draftId": id}), "Undo send"))
    }
    /// Undo while the draft waits is `cancel_send`; once the job has sent,
    /// the time it went is the answer.
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let (_dig, store) = dig_and_store(ctx, &restore)?;
        let id: String = arg(&restore, "draftId")?;
        match repo::drafts::get(&store, &id)? {
            Some(d) if d.send_at.is_some() => CancelSend.execute(ctx, restore).await,
            Some(_) => Err(RiddleError::invalid(
                "the send was already cancelled; the draft is open",
            )),
            None => {
                let sent_at = repo::sync_state::get(&store, &keys::sent_at(&id))?
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
                    .map(|t| t.with_timezone(&chrono::Utc));
                match sent_at {
                    Some(t) => Err(RiddleError::invalid(format!(
                        "already sent at {}",
                        when_phrase(&ctx.services, &t)
                    ))),
                    None => Err(RiddleError::not_found(format!("no draft {id}"))),
                }
            }
        }
    }
}

/// A scheduled send back to a draft: clears the time, cancels the job, and
/// the composer can reopen it. Undo schedules it again for the same time.
pub struct CancelSend;
#[async_trait]
impl Action for CancelSend {
    fn meta(&self) -> ActionMeta {
        meta("cancel_send", "Cancel a scheduled send; the draft reopens")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .confirm(ConfirmationPolicy::InPlaceUndo)
            .autonomy(Autonomy::Act)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &args)?;
        let id: String = arg(&args, "draftId")?;
        let mut draft = get_draft(&store, &id)?;
        let Some(was_at) = draft.send_at else {
            return Err(RiddleError::invalid("the draft is not scheduled to send"));
        };
        cancel_scheduled_job(ctx, &dig, &id);
        draft.send_at = None;
        draft.sending = false;
        draft.updated_at = ctx.services.clock.now();
        repo::drafts::upsert(&store, &draft)?;
        if let Err(e) = repo::sync_state::clear(&store, &keys::scheduled_by(&id)) {
            riddle_observability::swallowed!(Category::Actions, "draft_scheduled_by", e);
        }
        rinfo!(
            Category::Actions,
            "scheduled send of draft {} in dig {} cancelled",
            id,
            dig.id
        );
        Ok(ActionResult::ok(
            serde_json::to_value(&draft)?,
            "Cancelled the send; the draft is open again",
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &id)])
        .with_inputs(json!({"digId": dig.id, "draftId": id, "wasSendAt": was_at}))
        .with_undo(
            json!({"digId": dig.id, "draftId": id, "sendAt": was_at}),
            "Schedule it again",
        ))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        let (dig, store) = dig_and_store(ctx, &restore)?;
        let id: String = arg(&restore, "draftId")?;
        let at: chrono::DateTime<chrono::Utc> = arg(&restore, "sendAt")?;
        if at <= ctx.services.clock.now() {
            return Err(RiddleError::invalid(format!(
                "{} has passed; send the draft again",
                when_phrase(&ctx.services, &at)
            )));
        }
        let mut draft = get_draft(&store, &id)?;
        if draft.send_at.is_some() {
            return Err(RiddleError::invalid("the draft is already scheduled"));
        }
        draft.send_at = Some(at);
        draft.sending = true;
        draft.updated_at = ctx.services.clock.now();
        repo::drafts::upsert(&store, &draft)?;
        schedule_job(ctx, &dig, &store, &id, at)?;
        Ok(ActionResult::ok(
            serde_json::to_value(&draft)?,
            format!("Scheduled for {}", when_phrase(&ctx.services, &at)),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Draft, &id)])
        .with_inputs(json!({"digId": dig.id, "draftId": id, "sendAt": at}))
        .with_undo(json!({"digId": dig.id, "draftId": id}), "Undo send"))
    }
}

pub struct AddFixtureDig;
#[async_trait]
impl Action for AddFixtureDig {
    fn meta(&self) -> ActionMeta {
        meta("add_fixture_dig", "Add a synthetic (fixture) Dig")
            .mutating()
            .risk(Risk::Low)
            .autonomy(Autonomy::Trusted)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let name: String = arg(&args, "name")?;
        let email: String = arg(&args, "email")?;
        let seed: Option<u64> = opt(&args, "seed")?;
        let count: Option<u32> = opt(&args, "count")?;
        if !email.contains('@') {
            return Err(RiddleError::invalid("email must contain '@'"));
        }
        let index = ctx.services.stores.index();
        let now = ctx.services.clock.now();
        let dig = Dig {
            id: DigId::new(),
            name: name.clone(),
            email: email.to_lowercase(),
            provider: ProviderKind::Fixture,
            group: opt(&args, "group")?,
            privacy: opt(&args, "privacy")?.unwrap_or(PrivacyMode::CloudJudgment),
            projection: opt(&args, "projection")?.unwrap_or_default(),
            status: DigStatus::NotConnected,
            shadow_started_at: None,
            created_at: now,
            disabled: false,
            history_days: None,
            mailbox: None,
            aliases: vec![],
            signature: None,
        };
        repo::digs::upsert(&index, &dig)?;
        let store = ctx.services.stores.dig(&dig.id)?;
        let spec = FixtureSpec {
            seed: seed.unwrap_or_else(|| {
                u64::from_str_radix(&sha256_hex(dig.id.as_str())[..12], 16).unwrap_or(1)
            }),
            count: count.unwrap_or(400).clamp(1, 5000),
            email: dig.email.clone(),
            name: name.split(' ').next().unwrap_or("Matt").to_string(),
            days: 60,
        };
        let registry = ctx.services.require::<ProviderRegistry>()?;
        registry.save_fixture_spec(&dig.id, &spec)?;
        let provider = Arc::new(FixtureProvider::new(dig.id.clone(), spec.clone()));
        registry.insert_fixture(dig.id.clone(), provider);
        // Seed the profile so `directly_addressed` is defined (§2 User Profile).
        let mut profile = repo::user_profile::get(&index)?;
        if !profile.is_me(&dig.email) {
            profile.addresses.push(dig.email.clone());
            if profile.name.is_none() {
                profile.name = Some(spec.name.clone());
            }
            let domain = dig
                .email
                .rsplit_once('@')
                .map(|(_, d)| d.to_string())
                .unwrap_or_default();
            // A free mailbox is not an organisation: `gmail.com` there would
            // put every Gmail sender behind the Never Hidden gate.
            if !riddle_core::free_mail_domain(&domain)
                && !profile
                    .organisation_domains
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&domain))
            {
                profile.organisation_domains.push(domain);
            }
            repo::user_profile::put(&index, &profile)?;
        }
        let _ = store; // opened so the file exists before the first sync
        ctx.services.emit(RiddleEvent::DigStatusChanged {
            dig_id: dig.id.clone(),
            status: dig.status.clone(),
        });
        ctx.services.emit(RiddleEvent::SettingsChanged);
        rinfo!(
            Category::Actions,
            "added fixture dig {} (seed {}, count {})",
            dig.id,
            spec.seed,
            spec.count
        );
        Ok(ActionResult::ok(
            serde_json::to_value(&dig)?,
            format!("Added fixture Dig \"{name}\""),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Dig, &dig.id)])
        .with_inputs(json!({"digId": dig.id, "seed": spec.seed, "count": spec.count})))
    }
}

pub struct RemoveDig;
#[async_trait]
impl Action for RemoveDig {
    fn meta(&self) -> ActionMeta {
        meta(
            "remove_dig",
            "Remove a Dig and purge its store and credentials",
        )
        .mutating()
        .risk(Risk::Critical)
        .confirm(ConfirmationPolicy::TypeCount)
        .autonomy(Autonomy::Trusted)
        .build()
    }
    async fn preview(&self, ctx: &ActionContext, args: &Value) -> Result<Preview> {
        let (dig, store) = dig_and_store(ctx, args)?;
        let count = repo::messages::count(&store)?;
        Ok(Preview {
            summary: format!(
                "Remove Dig \"{}\" and its {count} cached messages",
                dig.name
            ),
            real_arguments: json!({"digId": dig.id, "name": dig.name, "count": count}),
        })
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, _store) = dig_and_store(ctx, &args)?;
        let index = ctx.services.stores.index();
        if let Some(registry) = ctx.services.get::<ProviderRegistry>() {
            registry.remove(&dig.id);
        }
        if let Some(creds) = ctx.services.get::<riddle_credentials::Credentials>() {
            if let Err(e) = creds.delete(&riddle_credentials::gmail_refresh_token_key(&dig.id)) {
                riddle_observability::swallowed!(
                    Category::Actions,
                    "credential_purge",
                    e,
                    "credential purge for dig {} failed",
                    dig.id
                );
            }
        }
        ctx.services.stores.remove_dig(&dig.id)?;
        repo::digs::remove(&index, &dig.id)?;
        // Drop it from its group.
        for mut g in repo::digs::list_groups(&index)? {
            if g.digs.contains(&dig.id) {
                g.digs.retain(|d| d != &dig.id);
                repo::digs::upsert_group(&index, &g)?;
            }
        }
        ctx.services.emit(RiddleEvent::SettingsChanged);
        rinfo!(Category::Actions, "removed dig {}", dig.id);
        let mut r = ActionResult::ok(
            json!({"removed": true}),
            format!("Removed Dig \"{}\"", dig.name),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Dig, &dig.id)])
        .with_inputs(json!({"digId": dig.id}));
        r.undo = UndoInfo::NotUndoable {
            reason: "the store was purged; add the Dig again to resync".into(),
        };
        Ok(r)
    }
}

pub struct UpdateDig;
#[async_trait]
impl Action for UpdateDig {
    fn meta(&self) -> ActionMeta {
        meta("update_dig", "Update a Dig's settings")
            .mutating()
            .reversible()
            .risk(Risk::Medium)
            .autonomy(Autonomy::Trusted)
            .changes_rules()
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let dig: Dig = arg(&args, "dig")?;
        let index = ctx.services.stores.index();
        let previous = repo::digs::get(&index, &dig.id)?
            .ok_or_else(|| RiddleError::not_found(format!("no Dig {}", dig.id)))?;
        // Provider kind and identity are not editable; status is runtime.
        let updated = Dig {
            provider: previous.provider,
            created_at: previous.created_at,
            status: previous.status.clone(),
            // Switched only by `set_dig_enabled`, so saving other settings
            // from a stale copy cannot turn an account back on.
            disabled: previous.disabled,
            ..dig
        };
        repo::digs::upsert(&index, &updated)?;
        ctx.services.emit(RiddleEvent::SettingsChanged);
        Ok(ActionResult::ok(
            serde_json::to_value(&updated)?,
            format!("Updated Dig \"{}\"", updated.name),
        )
        .with_affected(vec![EntityRef::new(EntityKind::Dig, &updated.id)])
        .with_inputs(json!({"digId": updated.id}))
        .with_undo(json!({"dig": previous}), "Restore previous settings"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        self.execute(ctx, restore).await
    }
}

/// Switch an account off or on without removing it. Off, Riddle stops
/// syncing and sifting it and leaves it out of everything that spans
/// accounts; its store, decisions and credentials stay, so switching it on
/// again catches up from where it stopped.
pub struct SetDigEnabled;
#[async_trait]
impl Action for SetDigEnabled {
    fn meta(&self) -> ActionMeta {
        meta(
            "set_dig_enabled",
            "Disable or re-enable an account, keeping its mail",
        )
        .mutating()
        .reversible()
        .risk(Risk::Low)
        .autonomy(Autonomy::Trusted)
        .changes_rules()
        .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (mut dig, _store) = dig_and_store(ctx, &args)?;
        let enabled: bool = arg(&args, "enabled")?;
        let was_enabled = !dig.disabled;
        dig.disabled = !enabled;
        let index = ctx.services.stores.index();
        repo::digs::upsert(&index, &dig)?;
        ctx.services.emit(RiddleEvent::SettingsChanged);
        ctx.services.emit(RiddleEvent::SummaryChanged);
        rinfo!(
            Category::Actions,
            "dig {} {}",
            dig.id,
            if enabled { "enabled" } else { "disabled" }
        );
        let summary = if enabled {
            format!("Enabled \"{}\"; it syncs and sifts again", dig.name)
        } else {
            format!("Disabled \"{}\"; its mail is kept", dig.name)
        };
        Ok(
            ActionResult::ok(json!({"digId": dig.id, "enabled": enabled}), summary)
                .with_affected(vec![EntityRef::new(EntityKind::Dig, &dig.id)])
                .with_inputs(json!({"digId": dig.id, "enabled": enabled}))
                .with_undo(
                    json!({"digId": dig.id, "enabled": was_enabled}),
                    if was_enabled {
                        "Enable it again"
                    } else {
                        "Disable it again"
                    },
                ),
        )
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        self.execute(ctx, restore).await
    }
}

pub struct SaveDigGroup;
#[async_trait]
impl Action for SaveDigGroup {
    fn meta(&self) -> ActionMeta {
        meta("save_dig_group", "Create or update a Dig Group")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .autonomy(Autonomy::Trusted)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let group: DigGroup = arg(&args, "group")?;
        if group.name.trim().is_empty() {
            return Err(RiddleError::invalid("a group needs a name"));
        }
        let index = ctx.services.stores.index();
        let previous = repo::digs::list_groups(&index)?
            .into_iter()
            .find(|g| g.name == group.name);
        repo::digs::upsert_group(&index, &group)?;
        // A Dig belongs to at most one group: move members, clear leavers.
        for mut dig in repo::digs::list(&index)? {
            let member = group.digs.contains(&dig.id);
            let was = dig.group.as_deref() == Some(&group.name);
            if member && !was {
                dig.group = Some(group.name.clone());
                repo::digs::upsert(&index, &dig)?;
            } else if !member && was {
                dig.group = None;
                repo::digs::upsert(&index, &dig)?;
            }
        }
        for mut other in repo::digs::list_groups(&index)? {
            if other.name != group.name && other.digs.iter().any(|d| group.digs.contains(d)) {
                other.digs.retain(|d| !group.digs.contains(d));
                repo::digs::upsert_group(&index, &other)?;
            }
        }
        ctx.services.emit(RiddleEvent::SettingsChanged);
        let restore = match previous {
            Some(p) => json!({"group": p}),
            None => json!({"removeGroup": group.name}),
        };
        Ok(ActionResult::ok(
            serde_json::to_value(&group)?,
            format!("Saved Dig Group \"{}\"", group.name),
        )
        .with_inputs(json!({"group": group.name, "digs": group.digs.len()}))
        .with_undo(restore, "Restore previous group"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        if let Some(name) = restore.get("removeGroup").and_then(|v| v.as_str()) {
            let index = ctx.services.stores.index();
            for mut dig in repo::digs::list(&index)? {
                if dig.group.as_deref() == Some(name) {
                    dig.group = None;
                    repo::digs::upsert(&index, &dig)?;
                }
            }
            repo::digs::remove_group(&index, name)?;
            ctx.services.emit(RiddleEvent::SettingsChanged);
            return Ok(ActionResult::ok(
                json!({"removed": name}),
                format!("Removed Dig Group \"{name}\""),
            ));
        }
        self.execute(ctx, restore).await
    }
}

/// What refers to a group by name: Meshes scoped to it and Strata scoped to
/// it. Renaming or deleting the group would leave them scoped to nothing and
/// quietly stop them applying, so both refuse while this is not empty.
pub fn group_users(store: &Store, name: &str) -> Result<Vec<String>> {
    let mut users: Vec<String> = repo::meshes::list_latest(store, false)?
        .into_iter()
        .filter(|m| matches!(&m.scope, MeshScope::DigGroup { group } if group == name))
        .map(|m| format!("Mesh \"{}\"", m.name))
        .collect();
    users.extend(
        repo::strata::list(store, false)?
            .into_iter()
            .filter(|s| s.scope_group.as_deref() == Some(name))
            .map(|s| format!("Stratum \"{}\"", s.name)),
    );
    Ok(users)
}

fn refuse_if_used(store: &Store, name: &str, verb: &str) -> Result<()> {
    let users = group_users(store, name)?;
    if users.is_empty() {
        return Ok(());
    }
    Err(RiddleError::invalid(format!(
        "{} {} scoped to \"{name}\"; change {} scope before you {verb} the group",
        users.join(", "),
        if users.len() == 1 { "is" } else { "are" },
        if users.len() == 1 { "its" } else { "their" },
    )))
}

fn find_group(store: &Store, name: &str) -> Result<DigGroup> {
    repo::digs::list_groups(store)?
        .into_iter()
        .find(|g| g.name == name)
        .ok_or_else(|| RiddleError::not_found(format!("no group \"{name}\"")))
}

/// Rename a group, keeping its accounts. Account membership is stored on
/// both sides (the group's list and each Dig's `group`), so both move.
pub struct RenameDigGroup;
#[async_trait]
impl Action for RenameDigGroup {
    fn meta(&self) -> ActionMeta {
        meta("rename_dig_group", "Rename a Dig Group")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .autonomy(Autonomy::Trusted)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let from: String = arg(&args, "from")?;
        let to: String = arg::<String>(&args, "to")?.trim().to_string();
        if to.is_empty() {
            return Err(RiddleError::invalid("a group needs a name"));
        }
        let index = ctx.services.stores.index();
        let group = find_group(&index, &from)?;
        if to == from {
            return Ok(ActionResult::ok(json!({"name": to}), "Nothing to rename"));
        }
        if repo::digs::list_groups(&index)?
            .iter()
            .any(|g| g.name != from && g.name.eq_ignore_ascii_case(&to))
        {
            return Err(RiddleError::invalid(format!(
                "a group called \"{to}\" exists"
            )));
        }
        refuse_if_used(&index, &from, "rename")?;
        repo::digs::upsert_group(
            &index,
            &DigGroup {
                used_by: vec![],
                name: to.clone(),
                digs: group.digs.clone(),
            },
        )?;
        repo::digs::remove_group(&index, &from)?;
        for mut dig in repo::digs::list(&index)? {
            if dig.group.as_deref() == Some(from.as_str()) {
                dig.group = Some(to.clone());
                repo::digs::upsert(&index, &dig)?;
            }
        }
        ctx.services.emit(RiddleEvent::SettingsChanged);
        Ok(ActionResult::ok(
            json!({"name": to}),
            format!("Renamed Dig Group \"{from}\" to \"{to}\""),
        )
        .with_inputs(json!({"from": from, "to": to}))
        .with_undo(json!({"from": to, "to": from}), "Rename it back"))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        self.execute(ctx, restore).await
    }
}

/// Delete a group. Its accounts stay; they just belong to no group.
pub struct DeleteDigGroup;
#[async_trait]
impl Action for DeleteDigGroup {
    fn meta(&self) -> ActionMeta {
        meta("delete_dig_group", "Delete a Dig Group (its accounts stay)")
            .mutating()
            .reversible()
            .risk(Risk::Low)
            .autonomy(Autonomy::Trusted)
            .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let name: String = arg(&args, "name")?;
        let index = ctx.services.stores.index();
        let group = find_group(&index, &name)?;
        refuse_if_used(&index, &name, "delete")?;
        for mut dig in repo::digs::list(&index)? {
            if dig.group.as_deref() == Some(name.as_str()) {
                dig.group = None;
                repo::digs::upsert(&index, &dig)?;
            }
        }
        repo::digs::remove_group(&index, &name)?;
        ctx.services.emit(RiddleEvent::SettingsChanged);
        Ok(ActionResult::ok(
            json!({"removed": name}),
            format!("Deleted Dig Group \"{name}\""),
        )
        .with_inputs(json!({"group": name, "digs": group.digs.len()}))
        .with_undo(
            json!({"group": group}),
            "Restore the group and its accounts",
        ))
    }
    async fn undo(&self, ctx: &ActionContext, restore: Value) -> Result<ActionResult> {
        SaveDigGroup.execute(ctx, restore).await
    }
}

pub struct InjectFixtureMessage;
#[async_trait]
impl Action for InjectFixtureMessage {
    fn meta(&self) -> ActionMeta {
        meta(
            "inject_fixture_message",
            "Demo Mode: deliver a synthetic message to a fixture Dig",
        )
        .mutating()
        .risk(Risk::Low)
        .autonomy(Autonomy::Trusted)
        .build()
    }
    async fn execute(&self, ctx: &ActionContext, args: Value) -> Result<ActionResult> {
        let (dig, _store) = dig_and_store(ctx, &args)?;
        if dig.provider != ProviderKind::Fixture {
            return Err(RiddleError::invalid(
                "messages can only be injected into a fixture Dig",
            ));
        }
        let registry = ctx.services.require::<ProviderRegistry>()?;
        registry.provider_for(&dig)?;
        let fixture = registry
            .fixture(&dig.id)
            .ok_or_else(|| RiddleError::internal("fixture provider missing"))?;
        let template: String = opt(&args, "template")?.unwrap_or_else(|| "custom".into());
        let from: Option<String> = opt(&args, "from")?;
        let from = match from {
            Some(f) => Some(
                crate::mime::parse_address(&f)
                    .ok_or_else(|| RiddleError::invalid("from is not an address"))?,
            ),
            None => None,
        };
        let message =
            fixture.inject(&template, from, opt(&args, "subject")?, opt(&args, "body")?)?;
        if let Some(triggers) = ctx.services.get::<RefreshTriggers>() {
            triggers.trigger(Some(&dig.id));
        }
        let mut value = serde_json::to_value(&message)?;
        if let Some(o) = value.as_object_mut() {
            o.insert("messageId".into(), json!(message.id));
            o.insert("digId".into(), json!(dig.id));
        }
        let mut r = ActionResult::ok(value, format!("Injected a {template} message"))
            .with_affected(vec![EntityRef::new(EntityKind::Message, &message.id)])
            .with_inputs(json!({"digId": dig.id, "template": template}));
        r.undo = UndoInfo::NotUndoable {
            reason: "a delivered message stays delivered; archive it instead".into(),
        };
        Ok(r)
    }
}

/// The Actions this crate contributes to the registry.
pub fn actions() -> Vec<Arc<dyn Action>> {
    vec![
        Arc::new(CreateDraft),
        Arc::new(UpdateDraft),
        Arc::new(DeleteDraft),
        Arc::new(AddDraftAttachment),
        Arc::new(RemoveDraftAttachment),
        Arc::new(SendMessage),
        Arc::new(CancelSend),
        Arc::new(AddFixtureDig),
        Arc::new(RemoveDig),
        Arc::new(UpdateDig),
        Arc::new(SetDigEnabled),
        Arc::new(SaveDigGroup),
        Arc::new(RenameDigGroup),
        Arc::new(DeleteDigGroup),
        Arc::new(InjectFixtureMessage),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use riddle_actions::{Runtime, RuntimeBuilder, Services};
    use riddle_store::Stores;

    fn runtime() -> Arc<Runtime> {
        let stores = Arc::new(Stores::in_memory().unwrap());
        let services = Arc::new(Services::new(
            stores.clone(),
            Arc::new(RecordingSink::default()),
            BuildStamp::from_env_vars("0", None, None, None, "test"),
        ));
        let registry = Arc::new(ProviderRegistry::new(stores.clone()));
        services.insert(registry.clone());
        services.insert(Arc::new(RefreshTriggers::new()));
        services.insert(Arc::new(riddle_credentials::Credentials::in_memory()));
        services.insert(Arc::new(DraftFiles::temp()));
        services.insert(Arc::new(AttachmentSourceHandle(Arc::new(
            crate::attachments::RegistryAttachmentSource { stores, registry },
        ))));
        let mut b = RuntimeBuilder::new(services);
        for a in actions() {
            b = b.register(a);
        }
        b.build()
    }

    async fn add_dig(rt: &Runtime) -> Dig {
        let out = rt
            .invoke_as_user(
                "add_fixture_dig",
                json!({"name": "Work", "email": "matt@example.com", "seed": 5, "count": 60}),
            )
            .await
            .unwrap();
        serde_json::from_value(out.result).unwrap()
    }

    #[tokio::test]
    async fn adding_a_fixture_dig_creates_the_row_the_store_the_provider_and_the_profile() {
        let rt = runtime();
        let dig = add_dig(&rt).await;
        assert_eq!(dig.provider, ProviderKind::Fixture);
        let index = rt.services.stores.index();
        assert!(repo::digs::get(&index, &dig.id).unwrap().is_some());
        let registry = rt.services.require::<ProviderRegistry>().unwrap();
        assert!(registry.fixture(&dig.id).is_some());
        assert_eq!(registry.fixture(&dig.id).unwrap().spec().seed, 5);
        assert!(repo::user_profile::get(&index)
            .unwrap()
            .is_me("matt@example.com"));
        // The spec is persisted, so a fresh registry rebuilds the same mailbox.
        let fresh = ProviderRegistry::new(rt.services.stores.clone());
        let p = fresh.provider_for(&dig).unwrap();
        assert_eq!(p.profile().await.unwrap().email, "matt@example.com");
        assert_eq!(fresh.fixture(&dig.id).unwrap().spec().seed, 5);
    }

    #[tokio::test]
    async fn drafts_round_trip_and_send_previews_the_real_recipients_and_is_not_undoable() {
        let rt = runtime();
        let dig = add_dig(&rt).await;
        let draft = Draft {
            dig_id: dig.id.clone(),
            to: vec![Address::new("priya@example.com", Some("Priya"))],
            subject: "Numbers".into(),
            body_text: "Here they are.".into(),
            updated_at: chrono::Utc::now(),
            ..Default::default()
        };
        let created: Draft = serde_json::from_value(
            rt.invoke_as_user("create_draft", json!({"digId": dig.id, "draft": draft}))
                .await
                .unwrap()
                .result,
        )
        .unwrap();
        assert!(created.provider_id.is_some());
        let store = rt.services.stores.dig(&dig.id).unwrap();
        assert_eq!(repo::drafts::list(&store).unwrap().len(), 1);

        let mut edited = created.clone();
        edited.subject = "Q3 numbers".into();
        rt.invoke_as_user("update_draft", json!({"digId": dig.id, "draft": edited}))
            .await
            .unwrap();
        assert_eq!(
            repo::drafts::get(&store, &created.id)
                .unwrap()
                .unwrap()
                .subject,
            "Q3 numbers"
        );

        let inv = ActionInvocation {
            action: "send_message".into(),
            args: json!({"digId": dig.id, "draftId": created.id}),
            principal: Principal::User,
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            confirmed: false,
            pending_id: None,
        };
        let err = rt.invoke(inv.clone()).await.unwrap_err();
        assert_eq!(err.kind, riddle_errors::ErrorKind::NeedsConfirmation);
        let pending: PendingAction = serde_json::from_value(err.detail.unwrap()).unwrap();
        assert_eq!(pending.confirmation, ConfirmationPolicy::TwoStep);
        assert_eq!(pending.real_arguments["to"][0], "priya@example.com");
        assert_eq!(pending.real_arguments["from"], "matt@example.com");

        let out = rt
            .invoke(ActionInvocation {
                pending_id: Some(pending.id),
                ..inv
            })
            .await
            .unwrap();
        let activity = repo::activities::get(
            &rt.services.stores.index(),
            out.activity_id.as_ref().unwrap(),
        )
        .unwrap()
        .unwrap();
        assert!(matches!(activity.undo, UndoInfo::NotUndoable { .. }));
        assert!(repo::drafts::list(&store).unwrap().is_empty());
        let registry = rt.services.require::<ProviderRegistry>().unwrap();
        assert_eq!(registry.fixture(&dig.id).unwrap().call_count("send"), 1);
        let sent_id: MessageId = serde_json::from_value(out.result["messageId"].clone()).unwrap();
        assert!(
            repo::messages::get(&store, &dig.id, &sent_id)
                .unwrap()
                .unwrap()
                .is_sent
        );
    }

    #[tokio::test]
    async fn injecting_a_message_reaches_the_fixture_and_triggers_a_refresh() {
        let rt = runtime();
        let dig = add_dig(&rt).await;
        let triggers = rt.services.require::<RefreshTriggers>().unwrap();
        let mut refreshes = triggers.subscribe();
        let out = rt
            .invoke_as_user(
                "inject_fixture_message",
                json!({"digId": dig.id, "template": "phishing", "subject": "Verify now"}),
            )
            .await
            .unwrap();
        let m: Message = serde_json::from_value(out.result).unwrap();
        assert_eq!(m.subject, "Verify now");
        assert_eq!(m.headers.authentication.spf, AuthVerdict::Fail);
        assert_eq!(
            refreshes.try_recv().unwrap(),
            Some(dig.id.clone()),
            "the injection asked for this Dig's refresh"
        );
        let err = rt
            .invoke_as_user(
                "inject_fixture_message",
                json!({"digId": dig.id, "template": "nope"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn groups_keep_a_dig_in_at_most_one_group_and_removal_purges_everything() {
        let rt = runtime();
        let a = add_dig(&rt).await;
        let b = rt
            .invoke_as_user(
                "add_fixture_dig",
                json!({"name": "Home", "email": "matt@home.example", "count": 20}),
            )
            .await
            .unwrap();
        let b: Dig = serde_json::from_value(b.result).unwrap();
        rt.invoke_as_user(
            "save_dig_group",
            json!({"group": {"name": "Work", "digs": [a.id, b.id]}}),
        )
        .await
        .unwrap();
        rt.invoke_as_user(
            "save_dig_group",
            json!({"group": {"name": "Personal", "digs": [b.id]}}),
        )
        .await
        .unwrap();
        let index = rt.services.stores.index();
        let groups = repo::digs::list_groups(&index).unwrap();
        assert_eq!(
            groups.iter().find(|g| g.name == "Work").unwrap().digs,
            vec![a.id.clone()]
        );
        assert_eq!(
            repo::digs::get(&index, &b.id)
                .unwrap()
                .unwrap()
                .group
                .as_deref(),
            Some("Personal")
        );

        let inv = ActionInvocation {
            action: "remove_dig".into(),
            args: json!({"digId": b.id}),
            principal: Principal::User,
            dig_id: None,
            idempotency_key: None,
            confirmed: true,
            pending_id: None,
        };
        rt.invoke(inv).await.unwrap();
        assert!(repo::digs::get(&index, &b.id).unwrap().is_none());
        assert!(repo::digs::list_groups(&index)
            .unwrap()
            .iter()
            .find(|g| g.name == "Personal")
            .unwrap()
            .digs
            .is_empty());
        assert!(rt
            .services
            .require::<ProviderRegistry>()
            .unwrap()
            .get(&b.id)
            .is_none());
    }

    async fn grouped(rt: &Runtime) -> (Dig, Dig) {
        let a = add_dig(rt).await;
        let b = rt
            .invoke_as_user(
                "add_fixture_dig",
                json!({"name": "Home", "email": "matt@home.example", "count": 20}),
            )
            .await
            .unwrap();
        let b: Dig = serde_json::from_value(b.result).unwrap();
        rt.invoke_as_user(
            "save_dig_group",
            json!({"group": {"name": "Work", "digs": [a.id, b.id]}}),
        )
        .await
        .unwrap();
        (a, b)
    }

    fn group_of(rt: &Runtime, dig: &Dig) -> Option<String> {
        repo::digs::get(&rt.services.stores.index(), &dig.id)
            .unwrap()
            .unwrap()
            .group
    }

    #[tokio::test]
    async fn renaming_a_group_moves_its_accounts_and_undo_renames_it_back() {
        let rt = runtime();
        let (a, b) = grouped(&rt).await;
        rt.invoke_as_user("rename_dig_group", json!({"from": "Work", "to": "Clients"}))
            .await
            .unwrap();
        let index = rt.services.stores.index();
        let groups = repo::digs::list_groups(&index).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Clients");
        assert_eq!(groups[0].digs, vec![a.id.clone(), b.id.clone()]);
        assert_eq!(group_of(&rt, &a).as_deref(), Some("Clients"));

        rt.undo_via(
            "rename_dig_group",
            json!({"from": "Clients", "to": "Work"}),
            Principal::User,
            None,
            ActivityId::new(),
        )
        .await
        .unwrap();
        assert_eq!(group_of(&rt, &b).as_deref(), Some("Work"));
    }

    #[tokio::test]
    async fn a_rename_onto_an_existing_group_is_refused() {
        let rt = runtime();
        grouped(&rt).await;
        rt.invoke_as_user(
            "save_dig_group",
            json!({"group": {"name": "Home", "digs": []}}),
        )
        .await
        .unwrap();
        let err = rt
            .invoke_as_user("rename_dig_group", json!({"from": "Work", "to": "home"}))
            .await
            .unwrap_err();
        assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn deleting_a_group_keeps_its_accounts_and_undo_restores_membership() {
        let rt = runtime();
        let (a, b) = grouped(&rt).await;
        rt.invoke_as_user("delete_dig_group", json!({"name": "Work"}))
            .await
            .unwrap();
        let index = rt.services.stores.index();
        assert!(repo::digs::list_groups(&index).unwrap().is_empty());
        assert_eq!(repo::digs::list(&index).unwrap().len(), 2);
        assert_eq!(group_of(&rt, &a), None);

        rt.undo_via(
            "delete_dig_group",
            json!({"group": {"name": "Work", "digs": [a.id, b.id]}}),
            Principal::User,
            None,
            ActivityId::new(),
        )
        .await
        .unwrap();
        assert_eq!(group_of(&rt, &b).as_deref(), Some("Work"));
    }

    #[tokio::test]
    async fn a_group_a_stratum_is_scoped_to_can_be_neither_renamed_nor_deleted() {
        let rt = runtime();
        grouped(&rt).await;
        let index = rt.services.stores.index();
        repo::strata::upsert(
            &index,
            &Stratum {
                id: StratumId::new(),
                name: "Invoices".into(),
                version: 1,
                scope_group: Some("Work".into()),
                description: String::new(),
                proposed_by_riddle: false,
                message_count: 0,
                created_at: chrono::Utc::now(),
                deleted_at: None,
            },
        )
        .unwrap();
        for (action, args) in [
            ("rename_dig_group", json!({"from": "Work", "to": "Clients"})),
            ("delete_dig_group", json!({"name": "Work"})),
        ] {
            let err = rt.invoke_as_user(action, args).await.unwrap_err();
            assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
            assert!(
                err.message.contains("Stratum \"Invoices\""),
                "{}",
                err.message
            );
        }
        assert_eq!(repo::digs::list_groups(&index).unwrap()[0].name, "Work");
    }
}
