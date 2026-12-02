//! Assembly of settings, jobs, undo and the Task Centre, and the boot
//! sequence every client uses. Settings drive the AI and judge
//! configuration; the job runner drives the engine; the Task Centre reads
//! both.
//!
//! The sync loop in `start_background` polls at the adaptive cadence of
//! `cadence.rs` (DAILY_DRIVER_PLAN §9): it re-reads the presence signals
//! every few seconds and queues an `IncrementalSync` for every Dig when one
//! is due, at once when input follows a slower state. A fixed 45-second
//! tick ran the same all day and all night. Syncs the person causes stay
//! event-driven: window focus and Sync now go through `refresh_now`; a sent
//! message (its `send_message` Activity) and an outbox drain that applied
//! writes queue a follow-up sync (`enqueue_follow_up_sync`), so the change
//! and its echo reconcile together. The follow-up carries its own payload:
//! the queue dedupes a job onto one of the same kind, Dig and payload still
//! running, and the job asking is that running sync, which has listed.

use crate::ai::AiConfig;
use crate::cadence::{
    poll_every, poll_state, snap_to_active, CadenceStatus, NoSignals, PollState, PresenceSignals,
    PresenceSource, LOW_BATTERY_PCT,
};
use crate::domains::JudgeConfig;
use crate::App;
use async_trait::async_trait;
use riddle_actions::ActionContext;
use riddle_activity::{Entry, Ledger, NoProviderCheck, RuntimeHandle, UndoEngine};
use riddle_core::*;
use riddle_errors::Result;
use riddle_jobs::{
    DigStatusSource, JobContext, JobHandler, JobOutcome, JobQueue, JobSpec, Runner, SleepDetector,
    UsageBudgetGate, WakeHook, WakeReason,
};
use riddle_observability::{rdebug, rinfo, rwarn, swallowed, Category};
use riddle_settings::{
    ArmControl, JudgeProvider, KeySource, LlmProvider, Secret, SecretPresence, Settings,
    SettingsStore,
};
use riddle_store::repo;
use riddle_sync::engine::CancelFlag;
use std::sync::Arc;

/// The Degraded reason while no judge key is configured: what Riddle does
/// meanwhile, not what it lacks. "Judge unavailable" read as an outage on
/// an install that had never been given a key (17 Oct 2026).
pub const NO_JUDGE_KEY: &str = "Sorting by rules until you add a judge key; nothing hidden";

/// Where boot is, for the Task Centre before the core answers: the step
/// under way, done, or why it failed. A failure used to leave the first
/// step on screen for ever (19 Oct 2026).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BootState {
    #[default]
    NotStarted,
    At(String),
    Done,
    Failed(String),
}

#[derive(Default)]
pub struct BootStage(parking_lot::Mutex<BootState>);

impl BootStage {
    pub fn set(&self, state: BootState) {
        *self.0.lock() = state;
    }

    pub fn state(&self) -> BootState {
        self.0.lock().clone()
    }
}

/// When this process booted, so the scheduled-send job can say a message
/// was waiting while Riddle was closed.
pub struct BootedAt(pub chrono::DateTime<chrono::Utc>);

pub struct Ops {
    pub settings: Arc<SettingsStore>,
    pub queue: Arc<JobQueue>,
    pub runner: Arc<Runner>,
    pub undo: Arc<UndoEngine>,
    pub budget: Arc<UsageBudgetGate>,
    /// The poll cadence the sync loop is in, and the follow-ups asked of it.
    pub cadence: Arc<CadenceStatus>,
}

/// Presence of secrets, derived at read time and never stored (§12).
struct Presence {
    app: Arc<App>,
}

impl SecretPresence for Presence {
    fn is_present(&self, secret: &Secret) -> bool {
        let creds = self.app.services.get::<riddle_credentials::Credentials>();
        match secret {
            Secret::JudgeApiKey { source, .. } => match source {
                KeySource::Env => ["TYPESAFE_API_KEY", "RIDDLE_JEV_API_KEY"]
                    .iter()
                    .any(|v| std::env::var(v).is_ok_and(|s| !s.trim().is_empty())),
                KeySource::Keychain => creds
                    .map(|c| c.present(riddle_credentials::JEV_API_KEY))
                    .unwrap_or(false),
                KeySource::Ssm => self.app.services.judge().is_some(),
            },
            Secret::GmailClientSecret => creds
                .map(|c| c.present(riddle_credentials::GMAIL_CLIENT_SECRET))
                .unwrap_or(false),
        }
    }
}

pub fn ai_config(s: &Settings) -> AiConfig {
    AiConfig {
        provider: match s.llm.provider {
            LlmProvider::Bedrock => "bedrock",
            LlmProvider::Scripted => "scripted",
            LlmProvider::Null => "null",
        }
        .into(),
        profile: if s.llm.profile.is_empty() {
            None
        } else {
            Some(s.llm.profile.clone())
        },
        region: s.llm.region.clone(),
        escalation_model: s.llm.escalation_model.clone(),
        director_model: s.llm.director_model.clone(),
        prompt_override_dir: None,
    }
}

pub fn judge_config(s: &Settings) -> JudgeConfig {
    JudgeConfig {
        provider: match s.judge.provider {
            JudgeProvider::Jev => "jev",
            JudgeProvider::Scripted => "scripted",
            JudgeProvider::Null => "null",
        }
        .into(),
        model: s.judge.model.clone(),
        key_source: match s.judge.key_source {
            KeySource::Env => "env",
            KeySource::Keychain => "keychain",
            KeySource::Ssm => "ssm",
        }
        .into(),
        ssm_profile: s.judge.ssm_profile.clone().unwrap_or_default(),
        ssm_parameter: s.judge.ssm_parameter.clone().unwrap_or_default(),
    }
}

/// Per-Dig status for the Task Centre and the Dig rows (§5).
pub struct AppDigStatus(pub Arc<App>);

impl AppDigStatus {
    /// Whether the Dig can reach its mailbox: a Gmail Dig needs its refresh
    /// token; a Fixture Dig is always reachable.
    fn signed_in(&self, dig: &Dig) -> bool {
        match dig.provider {
            ProviderKind::Fixture => true,
            ProviderKind::Gmail => self
                .0
                .services
                .get::<riddle_credentials::Credentials>()
                .is_some_and(|c| c.present(&riddle_credentials::gmail_refresh_token_key(&dig.id))),
        }
    }

    pub fn status_of(&self, dig: &Dig) -> Result<DigStatus> {
        let store = self.0.stores.dig(&dig.id)?;
        let initial_done = repo::sync_state::get(&store, repo::sync_state::INITIAL_SYNC_DONE)?
            .as_deref()
            == Some("1");
        // Only read before the first sync finishes: it was a full count of
        // the messages table at every job end (19 Oct 2026).
        let total = if initial_done {
            0
        } else {
            repo::messages::count(&store)?
        };
        // Inside the sync window only: the history backfill fills older mail
        // behind a caught-up account, and that mail is not "remaining".
        let unclassified = self.0.unclassified_in_window(&store)?;
        let pending = repo::outbox::pending_count(&store)?;
        // Degraded is derived below on every call, never read back from the
        // stored Dig: `refresh_dig_status` saves what this returns, so
        // returning a saved Degraded kept "first sync failed" and "judge
        // unavailable" on screen after the cause had cleared.
        if let DigStatus::Shadow { day, of } = &dig.status {
            return Ok(DigStatus::Shadow { day: *day, of: *of });
        }
        if !initial_done {
            // A failed first sync is a problem to show, not "Not connected":
            // the account is signed in and "Sync now" retries it. Any later
            // sync job (Sync now, the poll) supersedes the failure.
            let first = repo::jobs::latest_for_dig(
                &self.0.stores.index(),
                &dig.id,
                &[
                    JobKind::InitialSync.as_str(),
                    JobKind::CatchUp.as_str(),
                    JobKind::IncrementalSync.as_str(),
                ],
            )?;
            if let Some(Job {
                status: JobStatus::Failed { error },
                ..
            }) = first
            {
                return Ok(DigStatus::Degraded {
                    reason: format!("first sync failed ({error}); Sync now retries"),
                });
            }
        }
        // Before the rest: an account that is not syncing is not "Caught
        // up", whatever it held when it last synced.
        if let Some(since) = repo::sync_state::get(&store, repo::sync_state::SYNC_FAILING_SINCE)? {
            let failure = SyncFailure::parse(
                &repo::sync_state::get(&store, repo::sync_state::SYNC_FAILURE)?.unwrap_or_default(),
            );
            let since = chrono::DateTime::parse_from_rfc3339(&since)
                .map(|t| t.with_timezone(&chrono::Utc))
                .unwrap_or_else(|_| self.0.services.clock.now());
            if self.0.services.clock.now() - since >= failure.shows_after() {
                let last_synced_at = repo::sync_state::get(&store, repo::sync_state::LAST_SYNC_AT)?
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
                    .map(|t| t.with_timezone(&chrono::Utc));
                return Ok(DigStatus::SyncFailing {
                    failure,
                    since,
                    last_synced_at,
                });
            }
        }
        if total == 0 && !initial_done && !self.signed_in(dig) {
            return Ok(DigStatus::NotConnected);
        }
        if !initial_done {
            return Ok(DigStatus::CatchingUp {
                remaining: unclassified,
                total,
            });
        }
        // With mail waiting, no judge is Degraded, and so is a judge whose
        // breaker is open: the breaker opened and closed for a fortnight
        // while every Dig said "Sifting" (17 Oct 2026). The reason names
        // the retry time in the user's zone; the Task Centre shows it.
        if unclassified > 0 {
            match self.0.services.judge() {
                // No key where the settings look is a setup to finish, said
                // as what Riddle does meanwhile; a lookup that failed is a
                // failure.
                None if self.0.judge_not_set_up() => {
                    return Ok(DigStatus::Degraded {
                        reason: NO_JUDGE_KEY.into(),
                    });
                }
                None => {
                    return Ok(DigStatus::Degraded {
                        reason: "judge unavailable; nothing hidden".into(),
                    });
                }
                Some(judge) => {
                    match judge.health().breaker {
                        BreakerHealth::Open { until } => {
                            return Ok(DigStatus::Degraded {
                            reason: format!(
                                "judge paused after repeated failures, retrying at {}; nothing hidden",
                                self.0.local_clock(&until)
                            ),
                        });
                        }
                        BreakerHealth::HalfOpen => {
                            return Ok(DigStatus::Degraded {
                            reason: "judge paused after repeated failures, retrying now; nothing hidden".into(),
                        });
                        }
                        BreakerHealth::Closed { .. } | BreakerHealth::Unknown => {}
                    }
                }
            }
        }
        if unclassified > 0 {
            return Ok(DigStatus::Sifting {
                remaining: unclassified,
            });
        }
        if pending > 0 {
            return Ok(DigStatus::Projection { pending });
        }
        Ok(DigStatus::Synced)
    }
}

impl DigStatusSource for AppDigStatus {
    fn dig_statuses(&self) -> Result<Vec<DigStatusRow>> {
        let mut out = Vec::new();
        for dig in self.0.list_digs()? {
            let status = self.status_of(&dig)?;
            out.push(DigStatusRow {
                dig_id: dig.id.clone(),
                name: dig.name.clone(),
                status,
            });
        }
        Ok(out)
    }
}

/// One job kind → one engine pass. Long passes yield with a checkpoint so
/// the runner can pre-empt them (§55).
struct PassHandler {
    app: Arc<App>,
    kind: JobKind,
}

#[async_trait]
impl JobHandler for PassHandler {
    async fn run(&self, ctx: JobContext) -> Result<JobOutcome> {
        let cancel = CancelFlag::new();
        let dig_id = ctx.job.dig_id.clone();
        match self.kind {
            JobKind::SendScheduled => self.app.run_scheduled_send(&ctx).await,
            JobKind::TemporalSift => {
                let n = self.app.temporal_pass()?.len();
                ctx.progress.report(n as u64, Some(n as u64), "temporal");
                Ok(JobOutcome::done())
            }
            JobKind::Maintenance => {
                let cutoff = self.app.services.clock.now() - chrono::Duration::days(7);
                let pruned = repo::jobs::prune_finished(&self.app.stores.index(), &cutoff)?;
                let _ = self.app.stores.index().compact();
                for (_, s) in self.app.stores.open_digs() {
                    let _ = s.compact();
                }
                // Fetched attachments beyond the cap go, least recently
                // opened first; a failure here is a warning, not a failed job.
                if let Err(e) = self
                    .app
                    .evict_attachment_cache(crate::attachments::CACHE_CAP_BYTES)
                {
                    rwarn!(
                        Category::Jobs,
                        "attachment cache not evicted: {}",
                        e.kind.as_str()
                    );
                }
                ctx.progress.report(pruned, Some(pruned), "pruned jobs");
                Ok(JobOutcome::done())
            }
            _ => {
                let Some(dig_id) = dig_id else {
                    return Ok(JobOutcome::done());
                };
                let dig = self.app.dig(&dig_id)?;
                // Queued before the account was disabled: nothing to do
                // until it is enabled, when the scheduler queues it again.
                if dig.disabled {
                    rdebug!(Category::Sync, "job for disabled dig {} skipped", dig.id);
                    return Ok(JobOutcome::done());
                }
                let mut progress_fn = {
                    let p = ctx.progress.clone();
                    move |sp: riddle_sync::engine::SyncProgress| {
                        p.report(sp.done, sp.total, sp.step)
                    }
                };
                if ctx.cancel.is_cancelled() {
                    cancel.cancel();
                }
                if self.kind == JobKind::HistoryBackfill {
                    return self.backfill(&dig, &ctx, &cancel, &mut progress_fn).await;
                }
                // Bodies the run fetched, for the yield below: a catch-up
                // keeps running while bodies are still landing, so the Sift
                // behind it is never waiting on the 45-second poll for them.
                let bodies_before = self.bodies_left(&dig);
                if matches!(
                    self.kind,
                    JobKind::InitialSync | JobKind::CatchUp | JobKind::IncrementalSync
                ) {
                    // The poll during an unfinished first listing only makes
                    // sure the first sync is queued and leaves the listing to
                    // it, so the Task Centre shows one job with its done/total.
                    if self.kind == JobKind::IncrementalSync && !self.app.initial_sync_done(&dig)? {
                        self.app.enqueue_initial_sync(&dig);
                        return Ok(JobOutcome::done());
                    }
                    ctx.progress.set_unit("messages");
                    // A failing sync is said on the account, not only in the
                    // log: twenty thousand syncs over two weeks failed on an
                    // expired sign-in while the job reported "completed" and
                    // the account "Caught up", so Sync now looked like it worked.
                    let result = self.app.sync_pass(&dig, &cancel, &mut progress_fn).await;
                    self.app
                        .record_sync_result(&dig.id, result.as_ref().err().map(|e| e.kind));
                    match result {
                        Ok(report) => {
                            // The provider answered: the Task Centre's "heard".
                            if let Some(ops) = self.app.services.get::<Ops>() {
                                ops.cadence.heard(self.app.services.clock.now());
                            }
                            if !report.complete && !ctx.cancel.is_cancelled() {
                                // Pages left: Sift what has landed while the
                                // next run lists; the token is in sync state.
                                self.app.enqueue_sift(&dig);
                                self.app.refresh_dig_status(&dig.id);
                                return Ok(JobOutcome::yield_with(serde_json::json!({
                                    "listed": report.listed,
                                    "total": report.total,
                                })));
                            }
                            if report.kind == riddle_sync::SyncKind::Initial
                                || self.kind == JobKind::CatchUp
                            {
                                // The window is listed: the history behind it
                                // follows at Backfill priority (§53); a wake's
                                // catch-up re-arms one that failed.
                                self.app.enqueue_history_backfill(&dig);
                            }
                            if report.kind == riddle_sync::SyncKind::Initial
                                && self.app.install_packs_on_first_sync()
                            {
                                // The first listing is in: the rules every
                                // mailbox starts with go on now, so the Sift
                                // behind this has rules to decide with.
                                self.app.install_packs_after_first_listing(&dig);
                            }
                        }
                        Err(e)
                            if e.kind.is_transient()
                                || e.kind == riddle_errors::ErrorKind::ProviderAuth =>
                        {
                            rwarn!(
                                Category::Sync,
                                "sync of {} deferred: {}",
                                dig.id,
                                e.kind.as_str()
                            );
                        }
                        Err(e) => return Err(e),
                    }
                }
                if matches!(
                    self.kind,
                    JobKind::Sift
                        | JobKind::CatchUp
                        | JobKind::IncrementalSync
                        | JobKind::InitialSync
                        | JobKind::HistoricalSift
                ) {
                    let report = self.app.sift_pass(&dig, 100, Some(&cancel)).await?;
                    ctx.progress.report(
                        report.processed,
                        Some(report.processed + report.remaining),
                        "sifting",
                    );
                    let bodies_after = self.bodies_left(&dig);
                    let bodies_landing =
                        matches!(self.kind, JobKind::InitialSync | JobKind::CatchUp)
                            && bodies_after > 0
                            && bodies_after < bodies_before;
                    let backlog = report.remaining > 0 && report.processed > 0;
                    if (backlog || bodies_landing) && !ctx.cancel.is_cancelled() {
                        self.app.refresh_dig_status(&dig.id);
                        return Ok(JobOutcome::yield_with(serde_json::json!({
                            "remaining": report.remaining,
                            "bodiesLeft": bodies_after,
                        })));
                    }
                }
                if matches!(
                    self.kind,
                    JobKind::Projection
                        | JobKind::CatchUp
                        | JobKind::IncrementalSync
                        | JobKind::Sift
                ) {
                    match self.app.projection_pass(&dig).await {
                        // Writes went out: a follow-up sync brings their
                        // echo in with whatever else arrived (§9).
                        Ok((applied, _)) if applied > 0 => self.app.enqueue_follow_up_sync(&dig),
                        Ok(_) => {}
                        Err(e) => rwarn!(
                            Category::Projection,
                            "projection on {} deferred: {}",
                            dig.id,
                            e.kind.as_str()
                        ),
                    }
                }
                self.app.refresh_dig_status(&dig.id);
                Ok(JobOutcome::done())
            }
        }
    }
}

impl PassHandler {
    /// One run of the history backfill (§53): `pages_per_run` pages of older
    /// mail with their bodies, then a yield so the queue sifts them and
    /// the poll gets its turn. An error goes to the runner: transient ones
    /// retry with back-off, and a failed job is re-armed by the next wake's
    /// catch-up from the token kept in sync state.
    async fn backfill(
        &self,
        dig: &Dig,
        ctx: &JobContext,
        cancel: &CancelFlag,
        progress_fn: &mut (dyn FnMut(riddle_sync::engine::SyncProgress) + Send),
    ) -> Result<JobOutcome> {
        ctx.progress.set_unit("messages");
        let report = self.app.backfill_pass(dig, cancel, progress_fn).await?;
        if report.added > 0 {
            // Older mail is sifted like any other, after the current
            // backlog: the backlog query is newest first.
            self.app.enqueue_sift(dig);
        }
        if !report.complete && !ctx.cancel.is_cancelled() {
            return Ok(JobOutcome::yield_with(serde_json::json!({
                "listed": report.listed,
                "total": report.total,
            })));
        }
        Ok(JobOutcome::done())
    }

    /// Messages of the Dig still without a body; 0 when the store cannot
    /// say, so a store error never keeps a job yielding.
    fn bodies_left(&self, dig: &Dig) -> u64 {
        self.app
            .stores
            .dig(&dig.id)
            .and_then(|s| repo::messages::count_without_body(&s))
            .unwrap_or(0)
    }
}

struct Wake(Arc<App>);
impl WakeHook for Wake {
    fn on_wake(&self, reason: WakeReason) {
        rinfo!(Category::Jobs, "wake: {:?}; refreshing every Dig", reason);
        self.0.enqueue_catch_up_all();
    }
}

impl App {
    /// The `SendScheduled` job (`docs/DAILY_DRIVER_PLAN.md` §8): the send
    /// `send_message` would have done at once, when the draft's time comes.
    /// Activity records it under the user with the scheduling Activity as
    /// provenance; a job whose due time is before this boot was waiting
    /// while Riddle was closed, and the row says so. A draft that is gone
    /// or no longer scheduled was cancelled meanwhile: nothing to do. A
    /// send that cannot go (no recipients, a file gone) reopens the draft
    /// and fails the job so the Task Centre shows it; a provider that is
    /// away is the runner's retry.
    pub async fn run_scheduled_send(&self, ctx: &JobContext) -> Result<JobOutcome> {
        let dig_id: DigId = serde_json::from_value(ctx.payload["digId"].clone())
            .map_err(|_| riddle_errors::RiddleError::invalid("send job without digId"))?;
        let draft_id = ctx.payload["draftId"]
            .as_str()
            .ok_or_else(|| riddle_errors::RiddleError::invalid("send job without draftId"))?
            .to_string();
        let dig = self.dig(&dig_id)?;
        let store = self.stores.dig(&dig.id)?;
        let Some(draft) = repo::drafts::get(&store, &draft_id)? else {
            rinfo!(
                Category::Actions,
                "scheduled send of draft {} skipped: the draft is gone",
                draft_id
            );
            return Ok(JobOutcome::done());
        };
        let Some(due) = draft.send_at else {
            rinfo!(
                Category::Actions,
                "scheduled send of draft {} skipped: no longer scheduled",
                draft_id
            );
            return Ok(JobOutcome::done());
        };
        let scheduled_by =
            repo::sync_state::get(&store, &format!("draft_scheduled_by:{draft_id}"))?
                .map(ActivityId::from);
        let action_ctx = ActionContext {
            services: self.services.clone(),
            principal: Principal::User,
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            activity_id: ActivityId::new(),
        };
        ctx.progress.set_unit("bytes");
        let reporter = ctx.progress.clone();
        let progress = move |sent: u64, total: u64| {
            if total > 0 {
                reporter.report(sent, Some(total), "uploading");
            }
        };
        let subject = draft.subject.clone();
        let ledger = Ledger::new(
            self.stores.index(),
            self.events.clone(),
            self.services.clock.clone(),
        );
        let waited = self
            .services
            .get::<BootedAt>()
            .is_some_and(|b| ctx.job.due_at.unwrap_or(due) < b.0);
        let when = riddle_mail::actions::when_phrase(&self.services, &due);
        let provenance = Provenance {
            mechanism: DecisionMechanism::User,
            mesh_id: None,
            mesh_version: None,
            mesh_name: None,
            trace_id: None,
            note: Some(match &scheduled_by {
                Some(id) => format!("Scheduled for {when} by Activity {id}"),
                None => format!("Scheduled for {when}"),
            }),
        };
        match riddle_mail::actions::send_now(
            &self.services,
            &action_ctx,
            &dig,
            &store,
            draft,
            Some(&progress),
        )
        .await
        {
            Ok(out) => {
                let summary = if waited {
                    "Sent 1 message that was waiting while Riddle was closed".to_string()
                } else {
                    format!("Sent \"{subject}\"")
                };
                let mut entry = Entry::new(Actor::User, "send_message", summary)
                    .affected(vec![EntityRef::new(EntityKind::Message, &out.message_id)])
                    .inputs(serde_json::json!({
                        "digId": dig.id, "draftId": draft_id, "recipients": out.recipients,
                        "attachments": out.attachments, "sendAt": due, "scheduledBy": scheduled_by,
                    }))
                    .provenance(provenance)
                    .not_undoable("a sent message cannot be recalled")
                    .dig(dig.id.clone());
                if waited {
                    entry = entry.why(format!("\"{subject}\" was due at {when}"));
                }
                if let Err(e) = ledger.append(entry) {
                    swallowed!(
                        Category::Actions,
                        "scheduled_send_activity",
                        e,
                        "sent draft {} not recorded in Activity",
                        draft_id
                    );
                }
                self.enqueue_follow_up_sync(&dig);
                Ok(JobOutcome::done())
            }
            Err(e) if e.kind.is_transient() || e.kind == riddle_errors::ErrorKind::ProviderAuth => {
                rwarn!(
                    Category::Actions,
                    "scheduled send of draft {} deferred: {}",
                    draft_id,
                    e.kind.as_str()
                );
                Err(e)
            }
            Err(e) => {
                // The draft reopens so the person can fix it and send again.
                if let Ok(Some(mut d)) = repo::drafts::get(&store, &draft_id) {
                    d.send_at = None;
                    d.sending = false;
                    if let Err(le) = repo::drafts::upsert(&store, &d) {
                        swallowed!(Category::Actions, "scheduled_send_reopen", le);
                    }
                }
                let entry = Entry::new(
                    Actor::User,
                    "send_message",
                    format!("Scheduled send of \"{subject}\" failed; the draft is open again"),
                )
                .result(ActivityResult::Failed {
                    error: e.message.clone(),
                })
                .inputs(serde_json::json!({ "digId": dig.id, "draftId": draft_id, "sendAt": due }))
                .provenance(provenance)
                .not_undoable("nothing was sent")
                .dig(dig.id.clone());
                if let Err(le) = ledger.append(entry) {
                    swallowed!(Category::Actions, "scheduled_send_activity", le);
                }
                Err(e)
            }
        }
    }

    pub fn attach_settings(self: &Arc<Self>) -> Result<Arc<SettingsStore>> {
        let presence: Arc<dyn SecretPresence> = Arc::new(Presence { app: self.clone() });
        let events: Arc<dyn EventSink> = self.events.clone();
        let (config_dir, data_dir) = match (&self.config.config_dir, &self.config.data_dir) {
            (Some(c), Some(d)) => (c.clone(), d.clone()),
            _ => {
                let tmp =
                    std::env::temp_dir().join(format!("riddle-{}", uuid::Uuid::new_v4().simple()));
                (tmp.join("config"), tmp.join("data"))
            }
        };
        let store = Arc::new(SettingsStore::open(
            &config_dir,
            &data_dir,
            self.config.dev,
            presence,
            events,
        )?);
        self.services.insert(store.clone());
        self.load_autonomy(&store);
        Ok(store)
    }

    /// Install the saved autonomy levels, keeping the runtime's mailbox writes.
    fn load_autonomy(&self, store: &SettingsStore) {
        let mut policy = store.autonomy_policy();
        policy.writes = self.runtime.writes();
        policy.dev = self.config.dev;
        *self.runtime.policy.write() = policy;
    }

    /// Jobs, undo, Task Centre sources, settings and job Actions.
    pub fn attach_ops(self: &Arc<Self>, settings: Arc<SettingsStore>) -> Result<Arc<Ops>> {
        let queue = JobQueue::open(
            self.stores.index(),
            self.services.clock.clone(),
            self.events.clone(),
        )?;
        queue.watch_store_faults(&self.stores.index());
        let s = settings.settings();
        let budget = Arc::new(UsageBudgetGate::new(
            self.stores.clone(),
            s.budgets.daily_judge_usd,
            s.budgets.daily_llm_usd,
        ));
        let runner = Runner::new(queue.clone(), self.services.clone());
        runner.set_budget_gate(budget.clone());
        for kind in [
            JobKind::InitialSync,
            JobKind::CatchUp,
            JobKind::IncrementalSync,
            JobKind::HistoryBackfill,
            JobKind::Sift,
            JobKind::HistoricalSift,
            JobKind::Projection,
            JobKind::TemporalSift,
            JobKind::Maintenance,
            JobKind::SendScheduled,
        ] {
            runner.register(
                kind,
                Arc::new(PassHandler {
                    app: self.clone(),
                    kind,
                }),
            );
        }
        let undo = Arc::new(UndoEngine::new(Arc::new(NoProviderCheck)));
        self.services
            .insert(Arc::new(BootedAt(self.services.clock.now())));
        self.services.insert(queue.clone());
        self.services.insert(undo.clone());
        self.services
            .insert(Arc::new(RuntimeHandle::new(&self.runtime)));
        self.services
            .insert(Arc::new(ArmControl::new(&self.runtime)));
        self.services.insert(Arc::new(AppDigStatus(self.clone())));
        {
            let mut reg = self.runtime.registry.write();
            for a in riddle_settings::actions()
                .into_iter()
                .chain(riddle_jobs::actions())
                .chain(riddle_activity::actions())
            {
                reg.register(a);
            }
        }
        let ops = Arc::new(Ops {
            settings,
            queue,
            runner,
            undo,
            budget,
            cadence: Arc::new(CadenceStatus::default()),
        });
        self.services.insert(ops.clone());
        Ok(ops)
    }

    /// Start the runner, the sleep detector and the periodic schedule.
    pub fn start_background(self: &Arc<Self>, ops: &Arc<Ops>) {
        ops.runner.start();
        SleepDetector::new(
            ops.queue.clone(),
            self.services.clock.clone(),
            Arc::new(Wake(self.clone())),
        )
        .start();
        let app = self.clone();
        let queue = ops.queue.clone();
        let settings = ops.settings.clone();
        let cadence = ops.cadence.clone();
        // The shell registers the platform's signals before boot; without
        // them (CLI, tests) the loop reads as Active and polls as it did.
        let signals: Arc<dyn PresenceSignals> = self
            .services
            .get::<PresenceSource>()
            .map(|p| p.0.clone())
            .unwrap_or_else(|| Arc::new(NoSignals));
        tokio::spawn(async move {
            let mut temporal_tick = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
            let mut maintenance_tick =
                tokio::time::interval(std::time::Duration::from_secs(6 * 3600));
            let mut prev: Option<PollState> = None;
            let mut last_poll: Option<tokio::time::Instant> = None;
            loop {
                let sync = settings.settings().sync;
                let state = poll_state(signals.as_ref(), &sync, chrono::Local::now().time());
                let every = poll_every(state, &sync, signals.on_battery_below(LOW_BATTERY_PCT));
                cadence.set_state(state, every);
                if prev != Some(state) {
                    rinfo!(
                        Category::Sync,
                        "poll cadence {}: every {}",
                        state.as_str(),
                        every.map_or("never on its own".to_string(), |d| format!(
                            "{}s",
                            d.as_secs()
                        ))
                    );
                }
                let age = last_poll.map_or(std::time::Duration::MAX, |t| t.elapsed());
                let snap = prev.is_some_and(|p| snap_to_active(p, state, age));
                let due = snap || every.is_some_and(|e| age >= e);
                if due {
                    last_poll = Some(tokio::time::Instant::now());
                    if let Ok(digs) = app.list_digs() {
                        for d in digs {
                            let mut spec =
                                JobSpec::new(JobKind::IncrementalSync, format!("Sync {}", d.name))
                                    .dig(d.id.clone());
                            if snap {
                                spec = spec.priority(Priority::Interactive);
                            }
                            let _ = queue.enqueue(spec);
                        }
                    }
                }
                prev = Some(state);
                // Sleep until the next poll is due, re-reading the signals at
                // least every five seconds so a return from Away is seen.
                let until_due = every.map_or(std::time::Duration::from_secs(5), |e| {
                    e.saturating_sub(last_poll.map_or(std::time::Duration::ZERO, |t| t.elapsed()))
                });
                let nap = until_due.clamp(
                    std::time::Duration::from_millis(250),
                    std::time::Duration::from_secs(5),
                );
                tokio::select! {
                    _ = tokio::time::sleep(nap) => {}
                    _ = temporal_tick.tick() => { let _ = queue.enqueue(JobSpec::new(JobKind::TemporalSift, "Temporal Sift")); }
                    _ = maintenance_tick.tick() => { let _ = queue.enqueue(JobSpec::new(JobKind::Maintenance, "Maintenance")); }
                }
            }
        });
        // A sent message wants its sent copy and the thread's state back
        // from the provider: the send's Activity queues a follow-up sync.
        {
            let mut rx = self.events.subscribe();
            let app = self.clone();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(RiddleEvent::ActivityAppended { activity })
                            if activity.action == "send_message"
                                && activity.result == ActivityResult::Ok =>
                        {
                            if let Some(dig) = activity.dig_id.and_then(|id| app.dig(&id).ok()) {
                                app.enqueue_follow_up_sync(&dig);
                            }
                        }
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
        self.watch_failed_proposals();
        // Refresh requests from Actions (refresh_now, inject) become jobs. One
        // drain task for every Dig, looked up at request time, so an account
        // added after launch is refreshed like any other.
        if let Some(domains) = self.services.get::<crate::domains::Domains>() {
            let mut rx = domains.triggers.subscribe();
            let queue = ops.queue.clone();
            let app = self.clone();
            tokio::spawn(async move {
                loop {
                    let target = match rx.recv().await {
                        Ok(t) => t,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    };
                    let digs = match target {
                        Some(id) => app.dig(&id).ok().into_iter().collect(),
                        None => app.list_digs().unwrap_or_default(),
                    };
                    for d in digs {
                        let _ = queue.enqueue(
                            JobSpec::new(JobKind::IncrementalSync, format!("Refresh {}", d.name))
                                .dig(d.id.clone())
                                .priority(Priority::Interactive),
                        );
                    }
                }
            });
        }
        rinfo!(Category::Jobs, "background work started");
    }

    /// Queue an Interactive sync of the Dig after a send or an outbox drain
    /// (§9), so the change and its echo reconcile together. Its own payload
    /// keeps the queue from deduping it onto the sync that asked, which is
    /// still running and has already listed; two follow-ups dedupe onto
    /// each other. A follow-up that applies writes of its own does not
    /// chain another (it would dedupe onto itself): the next poll
    /// reconciles those.
    /// A Director proposal that failed at Apply goes back to the Director,
    /// which repairs it when the failure was the proposal's own fault
    /// (`riddle_agent::repair`). Started with the background work; public
    /// so a test can run it without the rest.
    pub fn watch_failed_proposals(self: &Arc<Self>) {
        let mut rx = self.events.subscribe();
        let app = self.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(RiddleEvent::ProposalFailed {
                        pending_id,
                        conversation_id: Some(_),
                        kind,
                        ..
                    }) => app.repair_proposal(&pending_id, kind),
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    /// Hand a failed Director proposal back to the Director. Bookkeeping
    /// for the failure the person already saw: a repair that cannot start
    /// is logged, never raised.
    pub fn repair_proposal(&self, pending_id: &str, kind: riddle_errors::ErrorKind) {
        let Some(director) = self.services.get::<riddle_agent::director::Director>() else {
            return;
        };
        let record = match repo::pending::get_proposal(&self.stores.index(), pending_id) {
            Ok(Some(r)) => r,
            Ok(None) => return rwarn!(Category::Director, "failed proposal not on record"),
            Err(e) => {
                return rwarn!(
                    Category::Director,
                    "failed proposal not read: {}",
                    e.kind.as_str()
                )
            }
        };
        if let Err(e) = director.repair(&record, kind) {
            rwarn!(
                Category::Director,
                "repair not started: {}",
                e.kind.as_str()
            );
        }
    }

    pub fn enqueue_follow_up_sync(&self, dig: &Dig) {
        if let Some(ops) = self.services.get::<Ops>() {
            let _ = ops.queue.enqueue(
                JobSpec::new(JobKind::IncrementalSync, format!("Sync {}", dig.name))
                    .dig(dig.id.clone())
                    .payload(serde_json::json!({ "followUp": true }))
                    .priority(Priority::Interactive),
            );
        }
    }

    pub fn enqueue_catch_up_all(&self) {
        let Some(ops) = self.services.get::<Ops>() else {
            return;
        };
        if let Ok(digs) = self.list_digs() {
            for d in digs {
                let _ = ops.queue.enqueue(
                    JobSpec::new(JobKind::CatchUp, format!("Catch up {}", d.name))
                        .dig(d.id.clone()),
                );
            }
        }
    }

    /// Whether the Dig's first listing has finished.
    pub fn initial_sync_done(&self, dig: &Dig) -> Result<bool> {
        let store = self.stores.dig(&dig.id)?;
        Ok(
            repo::sync_state::get(&store, repo::sync_state::INITIAL_SYNC_DONE)?.as_deref()
                == Some("1"),
        )
    }

    /// Queue the Dig's first sync (one per Dig: the queue dedupes).
    pub fn enqueue_initial_sync(&self, dig: &Dig) {
        if let Some(ops) = self.services.get::<Ops>() {
            let _ = ops.queue.enqueue(
                JobSpec::new(JobKind::InitialSync, format!("First sync of {}", dig.email))
                    .dig(dig.id.clone()),
            );
        }
    }

    /// Queue a Sift of the Dig's backlog, to run in the Judge class beside
    /// a listing in the Provider class (one per Dig: the queue dedupes).
    pub fn enqueue_sift(&self, dig: &Dig) {
        if let Some(ops) = self.services.get::<Ops>() {
            let _ = ops.queue.enqueue(
                JobSpec::new(JobKind::Sift, format!("Sift {}", dig.name)).dig(dig.id.clone()),
            );
        }
    }

    /// Queue the history backfill when the first listing is done and older
    /// mail is still to fetch (§53). Nothing when it is not due or already
    /// queued; a store that cannot say is left alone.
    pub fn enqueue_history_backfill(&self, dig: &Dig) {
        let Some(ops) = self.services.get::<Ops>() else {
            return;
        };
        match self.backfill_pending(dig) {
            Ok(true) => {
                let _ = ops.queue.enqueue(
                    JobSpec::new(
                        JobKind::HistoryBackfill,
                        format!("Fetching older mail for {}", dig.name),
                    )
                    .dig(dig.id.clone()),
                );
            }
            Ok(false) => {}
            Err(e) => swallowed!(
                Category::Sync,
                "backfill_pending",
                e,
                "could not tell whether {} has history to fetch",
                dig.id
            ),
        }
    }

    /// Recompute and store a Dig's status; emit the change (§5).
    /// Why a sync failed, from its error and the setup: a refused Gmail
    /// sign-in with no OAuth client configured is a missing setup, not an
    /// expired sign-in.
    fn sync_failure_of(&self, dig_id: &DigId, kind: riddle_errors::ErrorKind) -> SyncFailure {
        let failure = SyncFailure::from_kind(kind);
        if failure != SyncFailure::SignIn {
            return failure;
        }
        let gmail = self
            .dig(dig_id)
            .is_ok_and(|d| d.provider == ProviderKind::Gmail);
        let no_client = self
            .services
            .get::<riddle_settings::SettingsStore>()
            .is_some_and(|s| !s.settings().gmail.client_configured());
        if gmail && no_client {
            SyncFailure::NotSetUp
        } else {
            failure
        }
    }

    /// Record how a sync went, so the account can say it is not syncing.
    /// Every failure counts, not only an expired sign-in; the first one
    /// sets when it started, a sync that gets through clears it. A failure
    /// to record is logged and swallowed (bookkeeping never fails the work).
    pub fn record_sync_result(&self, dig_id: &DigId, error: Option<riddle_errors::ErrorKind>) {
        let result = self.stores.dig(dig_id).and_then(|store| {
            use repo::sync_state::{SYNC_FAILING_SINCE, SYNC_FAILURE};
            match error {
                Some(kind) => {
                    if repo::sync_state::get(&store, SYNC_FAILING_SINCE)?.is_none() {
                        let now = self.services.clock.now().to_rfc3339();
                        repo::sync_state::set(&store, SYNC_FAILING_SINCE, &now)?;
                    }
                    repo::sync_state::set(
                        &store,
                        SYNC_FAILURE,
                        self.sync_failure_of(dig_id, kind).as_str(),
                    )?;
                    Ok(true)
                }
                None => {
                    let was = repo::sync_state::get(&store, SYNC_FAILING_SINCE)?.is_some();
                    if was {
                        repo::sync_state::clear(&store, SYNC_FAILING_SINCE)?;
                        repo::sync_state::clear(&store, SYNC_FAILURE)?;
                    }
                    // Signing in again clears the record before this sync; the
                    // account's shown status still has to catch up.
                    let shown = self
                        .dig(dig_id)
                        .is_ok_and(|d| matches!(d.status, DigStatus::SyncFailing { .. }));
                    Ok(was || shown)
                }
            }
        });
        match result {
            // Each failing attempt re-reads the status, so a network outage
            // shows once it has lasted, not only on its first attempt.
            Ok(true) => self.refresh_dig_status(dig_id),
            Ok(false) => {}
            Err(e) => rwarn!(
                Category::Sync,
                "sync result of {dig_id} not recorded: {}",
                e.kind.as_str()
            ),
        }
    }

    pub fn refresh_dig_status(&self, dig_id: &DigId) {
        // A sync just ended for this Dig: its mail may now match a pack.
        crate::packs::forget_offers(&self.services);
        let Some(src) = self.services.get::<AppDigStatus>() else {
            return;
        };
        let Ok(mut dig) = self.dig(dig_id) else {
            return;
        };
        if let Ok(status) = src.status_of(&dig) {
            if status != dig.status {
                // Starting to fail is worth an interruption once; the banner
                // carries it after that.
                if let DigStatus::SyncFailing { failure, .. } = &status {
                    if !matches!(dig.status, DigStatus::SyncFailing { .. }) {
                        self.events.emit(RiddleEvent::Notify {
                            title: format!("{} is not syncing", dig.name),
                            body: failure.sentence().to_string(),
                            find_id: None,
                        });
                    }
                }
                dig.status = status.clone();
                let _ = repo::digs::upsert(&self.stores.index(), &dig);
                self.events.emit(RiddleEvent::DigStatusChanged {
                    dig_id: dig_id.clone(),
                    status,
                });
            }
        }
    }

    pub fn task_centre(&self) -> Result<TaskCentre> {
        match self.services.get::<BootStage>().map(|b| b.state()) {
            Some(BootState::At(what)) => {
                return Ok(self.booting_task_centre(Some(what), None));
            }
            Some(BootState::Failed(why)) => {
                return Ok(self.booting_task_centre(None, Some(why)));
            }
            _ => {}
        }
        let Some(ops) = self.services.get::<Ops>() else {
            return Ok(self.booting_task_centre(Some("Starting".into()), None));
        };
        let src = self.services.require::<AppDigStatus>()?;
        let mut tc = riddle_jobs::snapshot(
            &self.stores,
            &ops.queue,
            src.as_ref(),
            self.services.clock.as_ref(),
        );
        tc.judge = self.judge_health();
        tc.llm = self.llm_health();
        tc.polling = ops.cadence.snapshot();
        Ok(tc)
    }

    /// The Task Centre before the core is up: the accounts as last saved,
    /// no jobs, and what boot is doing right now or why it stopped.
    fn booting_task_centre(
        &self,
        booting: Option<String>,
        boot_error: Option<String>,
    ) -> TaskCentre {
        let digs = self
            .list_digs()
            .unwrap_or_default()
            .into_iter()
            .map(|d| DigStatusRow {
                dig_id: d.id,
                name: d.name,
                status: d.status,
            })
            .collect();
        TaskCentre {
            overall: OverallStatus::CatchingUp,
            digs,
            jobs: vec![],
            store_fault: self.stores.any_fault(),
            judge: None,
            llm: None,
            as_of: self.services.clock.now(),
            booting,
            boot_error,
            polling: None,
        }
    }

    /// Unclassified mail inside the sync window (`sync_options().window_days`;
    /// every message when there is no window). "Caught up" means the window
    /// is listed and sifted: the history backfill fills older mail behind
    /// it, and that mail is not what the Task Centre or the Summary count
    /// as remaining.
    pub fn unclassified_in_window(&self, store: &riddle_store::Store) -> Result<u64> {
        match self.sync_options().window_days {
            Some(days) => {
                let since = self.services.clock.now() - chrono::Duration::days(days);
                repo::messages::unclassified_count_since(store, &since)
            }
            None => repo::messages::unclassified_count(store),
        }
    }

    /// The judge's breaker and last calls; `None` with no judge configured.
    pub fn judge_health(&self) -> Option<ServiceHealth> {
        self.services.judge().map(|j| j.health())
    }

    /// No judge because none is set up: the settings read the key from the
    /// keychain and there is none there (production's default until a key
    /// is pasted), or the provider is `null`. Distinct from a judge that
    /// could not be built from SSM or the environment, which is a failure
    /// to show as one (`probe_judge`, `status_of`).
    pub fn judge_not_set_up(&self) -> bool {
        self.services.judge().is_none()
            && self
                .services
                .get::<SettingsStore>()
                .is_some_and(|s| s.settings().judge.not_set_up())
    }

    /// The LLM client's breaker and last calls; `None` with no LLM (the
    /// `null` provider installs a client that refuses, not a dependency to
    /// watch, so the settings say whether there is one).
    pub fn llm_health(&self) -> Option<ServiceHealth> {
        let configured = self
            .services
            .get::<SettingsStore>()
            .is_none_or(|s| s.settings().llm.provider != LlmProvider::Null);
        self.services
            .get::<crate::ai::AiServices>()
            .filter(|_| configured)
            .map(|ai| ai.llm.health())
    }

    /// A moment as HH:MM in the user's zone (`user_zone`: the profile's
    /// timezone, else UTC), for a status reason the person reads.
    pub fn local_clock(&self, at: &chrono::DateTime<chrono::Utc>) -> String {
        let zone = repo::user_profile::get(&self.stores.index())
            .ok()
            .and_then(|p| p.timezone);
        at.with_timezone(&user_zone(zone.as_deref()))
            .format("%H:%M")
            .to_string()
    }

    /// The full boot: settings, domains, AI, judge, ops. Background work
    /// starts only when `background` is true (the CLI runs passes itself).
    pub async fn boot(self: &Arc<Self>, background: bool) -> Result<Arc<Ops>> {
        self.boot_with(background, None).await
    }

    /// `boot` with a settings override applied first (tests, the CLI's flags).
    /// An `offline` config with no explicit override gets the offline one:
    /// the person's settings with the scripted judge, no LLM and no Gmail
    /// client, so no run reaches the network.
    pub async fn boot_with(
        self: &Arc<Self>,
        background: bool,
        override_settings: Option<Settings>,
    ) -> Result<Arc<Ops>> {
        let stage = self.services.get::<BootStage>();
        let at = |what: &str| {
            if let Some(s) = &stage {
                s.set(BootState::At(what.into()));
            }
        };
        at("Loading settings");
        let settings = self.attach_settings()?;
        let override_settings = override_settings.or_else(|| {
            self.config.offline.then(|| {
                let mut s = settings.settings();
                s.judge.provider = JudgeProvider::Scripted;
                s.llm.provider = LlmProvider::Null;
                s.gmail.client_id = String::new();
                s.gmail.use_builtin_client = false;
                s
            })
        });
        if let Some(o) = override_settings {
            // In memory only: an override is this run's, never the person's file.
            settings.override_in_memory(o)?;
            // The watcher starts below and only sees later saves.
            self.load_autonomy(&settings);
        }
        let s = settings.settings();
        self.services
            .insert(Arc::new(crate::live::SecretsChanged::default()));
        at("Connecting the mailbox");
        self.attach_domains(crate::live::gmail_config(&s))?;
        at("Starting the model client");
        self.attach_ai(&ai_config(&s));
        at("Resolving the judge key");
        self.attach_judge(&judge_config(&s)).await;
        at("Starting jobs");
        let ops = self.attach_ops(settings.clone())?;
        if let Some(s) = &stage {
            s.set(BootState::Done);
        }
        self.watch_settings(ops.clone(), settings);
        for d in self.list_digs()? {
            self.refresh_dig_status(&d.id);
        }
        self.record_system_timezone();
        // Stored decisions and facts from before this build catch up now:
        // off the boot path in the app, inline for the CLI and tests.
        if background {
            let app = self.clone();
            tokio::task::spawn_blocking(move || app.backfill_all());
            // Model comparison: which candidates the account may call, at
            // boot and every six hours, so a newly enabled model joins.
            let app = self.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_secs(6 * 3600));
                loop {
                    every.tick().await;
                    // Warn, not debug: a check that skips every six hours
                    // for a fortnight is worth a line in the warning tail.
                    if let Err(e) = app.probe_models().await {
                        rwarn!(
                            Category::Llm,
                            "model access check skipped: {}",
                            e.kind.as_str()
                        );
                    }
                }
            });
            self.start_background(&ops);
            self.enqueue_catch_up_all();
        } else {
            self.backfill_all();
        }
        Ok(ops)
    }

    /// Keep the profile's timezone the system's, so "Expires: end of day"
    /// ends the user's day. Every boot, because the person travels and the
    /// Mac follows; nothing else sets it. Bookkeeping: a failure is logged
    /// and the Finds it would time fall back to UTC.
    pub fn record_system_timezone(&self) {
        let zone = match iana_time_zone::get_timezone() {
            Ok(z) => z,
            Err(e) => {
                rwarn!(Category::App, "system timezone unreadable: {e}");
                return;
            }
        };
        let index = self.stores.index();
        let result = repo::user_profile::get(&index).and_then(|mut p| {
            if p.timezone.as_deref() == Some(zone.as_str()) {
                return Ok(());
            }
            p.timezone = Some(zone.clone());
            repo::user_profile::put(&index, &p)
        });
        if let Err(e) = result {
            swallowed!(Category::App, "system_timezone", e);
        }
    }

    /// Every boot-time backfill, each once per Dig.
    pub fn backfill_all(&self) {
        self.rewrite_all_reasons_in_words();
        // People first: the facts refresh copies each sender's rhythm.
        self.refresh_all_people_cadence();
        self.refresh_all_message_facts();
    }

    /// People recorded before `Person::cadence` existed gain it: every
    /// address of the Dig is refreshed once. Sync keeps it current after.
    pub fn refresh_all_people_cadence(&self) {
        // v2: `on_schedule` joined `cadence`; v3: `every_few_days`.
        // A person's mail spans Digs, and `open_digs` holds only those opened
        // so far: open every one first, or a Dig not yet touched this boot
        // would count as having no mail and be marked done.
        if let Err(e) = self.list_digs().and_then(|digs| {
            digs.iter()
                .try_for_each(|d| self.stores.dig(&d.id).map(drop))
        }) {
            rwarn!(
                Category::App,
                "people cadence deferred: {}",
                e.kind.as_str()
            );
            return;
        }
        self.once_per_dig("people_cadence_v3", |dig_id| {
            let profile = repo::user_profile::get(&self.stores.index())?;
            riddle_people::rebuild_for_dig(
                &self.stores.index(),
                &self.stores.open_digs(),
                dig_id,
                &profile,
                self.services.clock.now(),
            )
        });
    }

    /// Run `body` once on each Dig, remembering in the index store
    /// (`<key>:<dig id>`) which Digs it has run on. The one mechanism behind
    /// every boot-time backfill: two of them carried their own flag, their
    /// own "warn and go on" loop and their own count line. A failure on one
    /// Dig is reported and the rest go on; that Dig runs again next boot,
    /// because the flag is set only after the body succeeds. Tests clear the
    /// flag to run a body again.
    pub fn once_per_dig(&self, key: &str, body: impl Fn(&DigId) -> Result<usize>) {
        let index = self.stores.index();
        let digs = match self.list_digs() {
            Ok(d) => d,
            Err(e) => {
                rwarn!(Category::Sift, "{key} skipped: {}", e.kind.as_str());
                return;
            }
        };
        for d in digs {
            let flag = format!("{key}:{}", d.id);
            match repo::kv::get(&index, &flag) {
                Ok(Some(v)) if v == "1" => continue,
                Ok(_) => {}
                Err(e) => {
                    rwarn!(
                        Category::Sift,
                        "{key} on {} skipped: {}",
                        d.id,
                        e.kind.as_str()
                    );
                    continue;
                }
            }
            match body(&d.id) {
                Ok(n) => {
                    if let Err(e) = repo::kv::set(&index, &flag, "1") {
                        rwarn!(
                            Category::Sift,
                            "{key} on {} done but not recorded: {}",
                            d.id,
                            e.kind.as_str()
                        );
                    }
                    rinfo!(Category::Sift, "{key} on {}: {n} changed", d.id);
                }
                Err(e) => rwarn!(
                    Category::Sift,
                    "{key} on {} skipped: {}",
                    d.id,
                    e.kind.as_str()
                ),
            }
        }
    }
}
