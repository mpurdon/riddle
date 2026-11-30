//! Undo send and send later (`docs/DAILY_DRIVER_PLAN.md` §8): the user's
//! send with the delay on is scheduled and undoable until the job goes; a
//! send due while Riddle was closed goes on the next launch and says so;
//! an undo that comes after the job sent is refused with the time it went;
//! and the delay is the user's confirmation while the Director gets the
//! two-step card.

use riddle_app::{App, AppConfig};
use riddle_core::*;
use riddle_settings::{JudgeProvider, LlmProvider, Settings};
use riddle_store::repo;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

mod common;

async fn booted(delay: u32) -> (Arc<App>, Arc<riddle_app::ops::Ops>, Dig) {
    let (app, ops) = common::boot_scripted(false, |s| {
        s.autonomy.default = Autonomy::Act;
        s.compose.undo_send_seconds = delay;
    })
    .await;
    app.runtime.set_writes(ProviderWrites::Allow);
    let dig =
        common::fixture_dig_synced(&app, &ops, "Work", "matt@example.com", 9, 40, json!({})).await;
    (app, ops, dig)
}

async fn new_draft(app: &App, dig: &Dig, id: &str) -> Draft {
    let out = app
        .runtime
        .invoke_as_user(
            "create_draft",
            json!({"digId": dig.id, "draft": {
                "id": id,
                "to": [{"email": "priya@example.com"}],
                "subject": "Numbers",
                "bodyText": "Here they are."
            }}),
        )
        .await
        .unwrap();
    serde_json::from_value(out.result).unwrap()
}

fn send_calls(app: &App, dig: &Dig) -> u64 {
    // Built lazily after a restart: no provider yet means no sends yet.
    app.services
        .require::<riddle_mail::registry::ProviderRegistry>()
        .unwrap()
        .fixture(&dig.id)
        .map(|f| f.call_count("send"))
        .unwrap_or(0)
}

/// HH:MM of a moment in the profile's zone (boot records the Mac's).
fn clock_of(app: &App, at: chrono::DateTime<chrono::Utc>) -> String {
    let zone = repo::user_profile::get(&app.stores.index())
        .unwrap()
        .timezone;
    at.with_timezone(&riddle_core::user_zone(zone.as_deref()))
        .format("%H:%M")
        .to_string()
}

fn scheduled_jobs(ops: &riddle_app::ops::Ops) -> Vec<Job> {
    ops.queue
        .active()
        .into_iter()
        .filter(|j| j.kind == JobKind::SendScheduled)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_with_a_delay_schedules_and_undo_within_the_delay_reopens_the_draft() {
    let (app, ops, dig) = booted(10).await;
    let draft = new_draft(&app, &dig, "draft-delay").await;
    let before = send_calls(&app, &dig);
    let out = app
        .runtime
        .invoke_as_user(
            "send_message",
            json!({"digId": dig.id, "draftId": draft.id}),
        )
        .await
        .unwrap();
    assert_eq!(out.summary, "Sending in 10 s");
    assert_eq!(out.result["scheduled"], true);
    let scheduled = app.get_draft(&dig.id, &draft.id).unwrap();
    assert!(scheduled.sending);
    let at = scheduled.send_at.expect("scheduled");
    let wait = at - chrono::Utc::now();
    assert!(
        wait > chrono::Duration::seconds(8) && wait <= chrono::Duration::seconds(10),
        "{wait}"
    );
    let jobs = scheduled_jobs(&ops);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].due_at, Some(at));
    assert_eq!(jobs[0].status, JobStatus::Queued);
    // The Outbox lists it; the drafts list does not.
    assert_eq!(app.list_scheduled().unwrap()[0].id, draft.id);
    assert!(app.list_drafts(Some(&dig.id), false).unwrap().is_empty());
    assert_eq!(app.list_drafts(Some(&dig.id), true).unwrap().len(), 1);
    // The runner holds the job: nothing sends while the delay runs.
    assert!(ops.runner.run_until_idle(Duration::from_secs(2)).await);
    assert_eq!(send_calls(&app, &dig), before);
    let activity = repo::activities::get(&app.stores.index(), out.activity_id.as_ref().unwrap())
        .unwrap()
        .unwrap();
    assert!(matches!(activity.undo, UndoInfo::Undoable { .. }));

    let undone = app
        .runtime
        .invoke_as_user(
            "undo_activity",
            json!({"activityId": out.activity_id.unwrap()}),
        )
        .await
        .unwrap();
    assert!(
        undone.summary.to_lowercase().contains("undid"),
        "{}",
        undone.summary
    );
    let reopened = app.get_draft(&dig.id, &draft.id).unwrap();
    assert_eq!(reopened.send_at, None);
    assert!(!reopened.sending);
    assert!(scheduled_jobs(&ops).is_empty(), "the job was cancelled");
    assert!(app.list_scheduled().unwrap().is_empty());
    assert_eq!(app.list_drafts(Some(&dig.id), false).unwrap().len(), 1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(ops.runner.run_until_idle(Duration::from_secs(2)).await);
    assert_eq!(send_calls(&app, &dig), before, "nothing went");

    // `cancel_send` is also first-class: schedule again, cancel, undo the
    // cancel puts the schedule back for the same time.
    let again = app
        .runtime
        .invoke_as_user(
            "send_message",
            json!({"digId": dig.id, "draftId": draft.id, "sendAt": (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339()}),
        )
        .await
        .unwrap();
    assert!(
        again.summary.starts_with("Scheduled for "),
        "{}",
        again.summary
    );
    let at = app.get_draft(&dig.id, &draft.id).unwrap().send_at.unwrap();
    let cancelled = app
        .runtime
        .invoke_as_user("cancel_send", json!({"digId": dig.id, "draftId": draft.id}))
        .await
        .unwrap();
    assert_eq!(
        cancelled.summary,
        "Cancelled the send; the draft is open again"
    );
    assert_eq!(app.get_draft(&dig.id, &draft.id).unwrap().send_at, None);
    assert!(scheduled_jobs(&ops).is_empty());
    app.runtime
        .invoke_as_user(
            "undo_activity",
            json!({"activityId": cancelled.activity_id.unwrap()}),
        )
        .await
        .unwrap();
    assert_eq!(app.get_draft(&dig.id, &draft.id).unwrap().send_at, Some(at));
    assert_eq!(scheduled_jobs(&ops).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn undo_after_the_job_sent_fails_with_the_time_it_went() {
    let (app, ops, dig) = booted(10).await;
    let draft = new_draft(&app, &dig, "draft-sent").await;
    let before = send_calls(&app, &dig);
    let out = app
        .runtime
        .invoke_as_user(
            "send_message",
            json!({"digId": dig.id, "draftId": draft.id, "sendAt": (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339()}),
        )
        .await
        .unwrap();
    assert!(out.summary.starts_with("Scheduled for "), "{}", out.summary);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(ops.runner.run_until_idle(Duration::from_secs(30)).await);
    assert_eq!(send_calls(&app, &dig), before + 1, "the job sent it");
    let store = app.stores.dig(&dig.id).unwrap();
    assert!(repo::drafts::get(&store, &draft.id).unwrap().is_none());
    assert!(app.list_scheduled().unwrap().is_empty());
    let job = ops
        .queue
        .recent(20)
        .unwrap()
        .into_iter()
        .find(|j| j.kind == JobKind::SendScheduled)
        .unwrap();
    assert_eq!(job.status, JobStatus::Completed);

    // The job's Activity: under the user, with the scheduling row as provenance.
    let index = app.stores.index();
    let rows = repo::activities::since(&index, &(chrono::Utc::now() - chrono::Duration::hours(1)))
        .unwrap();
    let sent = rows
        .iter()
        .find(|a| a.action == "send_message" && a.summary.starts_with("Sent \"Numbers\""))
        .expect("the job recorded the send");
    assert_eq!(sent.actor, Actor::User);
    let note = sent.provenance.as_ref().unwrap().note.clone().unwrap();
    assert!(
        note.contains(out.activity_id.as_ref().unwrap().as_str()),
        "{note}"
    );
    assert!(matches!(sent.undo, UndoInfo::NotUndoable { .. }));

    let err = app
        .runtime
        .invoke_as_user(
            "undo_activity",
            json!({"activityId": out.activity_id.unwrap()}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
    assert!(
        err.message.starts_with("already sent at ")
            && err.message.len() == "already sent at HH:MM".len(),
        "{}",
        err.message
    );
    // Within a minute of now, in the profile's zone.
    let now = chrono::Utc::now();
    let said = err.message.trim_start_matches("already sent at ");
    let hhmm = clock_of(&app, now);
    assert!(
        said == hhmm || said == clock_of(&app, now - chrono::Duration::minutes(1)),
        "{said} vs {hhmm}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_with_a_delay_gets_in_place_undo_and_the_director_gets_two_step() {
    let (app, ops, dig) = booted(10).await;
    let draft = new_draft(&app, &dig, "draft-tier").await;
    let inv = |principal: Principal| ActionInvocation {
        action: "send_message".into(),
        args: json!({"digId": dig.id, "draftId": draft.id}),
        principal,
        dig_id: Some(dig.id.clone()),
        idempotency_key: None,
        confirmed: false,
        pending_id: None,
    };
    let tier = |err: riddle_errors::RiddleError| -> (ConfirmationPolicy, PendingAction) {
        assert_eq!(
            err.kind,
            riddle_errors::ErrorKind::NeedsConfirmation,
            "{err}"
        );
        let p: PendingAction = serde_json::from_value(err.detail.unwrap()).unwrap();
        (p.confirmation, p)
    };
    let (user_tier, p) = tier(app.runtime.invoke(inv(Principal::User)).await.unwrap_err());
    assert_eq!(user_tier, ConfirmationPolicy::InPlaceUndo);
    assert_eq!(p.real_arguments["to"][0], "priya@example.com");
    repo::pending::remove_pending(&app.stores.index(), &p.id).unwrap();

    let director = Principal::Director {
        conversation_id: ConversationId::new(),
        read_untrusted: false,
    };
    let (director_tier, p) = tier(app.runtime.invoke(inv(director)).await.unwrap_err());
    assert_eq!(director_tier, ConfirmationPolicy::TwoStep);
    assert_eq!(p.real_arguments["from"], "matt@example.com");
    repo::pending::remove_pending(&app.stores.index(), &p.id).unwrap();

    // The egress gate is unchanged: after untrusted content, approval,
    // with or without a time.
    let untrusted = Principal::Director {
        conversation_id: ConversationId::new(),
        read_untrusted: true,
    };
    let mut with_time = inv(untrusted);
    with_time.args["sendAt"] =
        json!((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
    let (gate, p) = tier(app.runtime.invoke(with_time).await.unwrap_err());
    assert_eq!(gate, ConfirmationPolicy::Approval);
    assert!(p.reason.contains("untrusted"), "{}", p.reason);
    repo::pending::remove_pending(&app.stores.index(), &p.id).unwrap();

    // The CLI never gets the delay: two-step, and the send goes at once.
    let (cli_tier, p) = tier(app.runtime.invoke(inv(Principal::Cli)).await.unwrap_err());
    assert_eq!(cli_tier, ConfirmationPolicy::TwoStep);
    repo::pending::remove_pending(&app.stores.index(), &p.id).unwrap();

    // With the delay off, the user gets the two-step card too.
    let mut s = ops.settings.settings();
    s.compose.undo_send_seconds = 0;
    ops.settings.override_in_memory(s).unwrap();
    let (off_tier, _) = tier(app.runtime.invoke(inv(Principal::User)).await.unwrap_err());
    assert_eq!(off_tier, ConfirmationPolicy::TwoStep);
    assert!(
        app.get_draft(&dig.id, &draft.id).unwrap().send_at.is_none(),
        "no confirmation scheduled anything"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scheduled_send_due_while_closed_runs_on_the_next_boot() {
    let dir = std::env::temp_dir().join(format!("riddle-sending-{}", JobId::new()));
    let config = AppConfig {
        data_dir: Some(dir.join("data")),
        config_dir: Some(dir.join("config")),
        cache_dir: Some(dir.join("cache")),
        dev: true,
        build: BuildStamp::from_env_vars("0", None, None, None, "test"),
        keychain_service: "dev.codenaked.riddle.test".into(),
        offline: true,
        log_dir: None,
    };
    let settings = || {
        let mut s = Settings::dev_defaults();
        s.judge.provider = JudgeProvider::Scripted;
        s.llm.provider = LlmProvider::Null;
        s.install_packs_on_first_sync = false;
        s.autonomy.default = Autonomy::Act;
        s.compose.undo_send_seconds = 10;
        s
    };
    let (dig_id, draft_id, scheduled_activity) = {
        let app = App::open(config.clone()).unwrap();
        let ops = app.boot_with(false, Some(settings())).await.unwrap();
        app.runtime.set_writes(ProviderWrites::Allow);
        let dig =
            common::fixture_dig_synced(&app, &ops, "Work", "matt@example.com", 9, 40, json!({}))
                .await;
        let draft = new_draft(&app, &dig, "draft-closed").await;
        let out = app
            .runtime
            .invoke_as_user(
                "send_message",
                json!({"digId": dig.id, "draftId": draft.id, "sendAt": (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339()}),
            )
            .await
            .unwrap();
        assert_eq!(app.list_scheduled().unwrap().len(), 1);
        ops.runner.stop();
        (dig.id.clone(), draft.id, out.activity_id.unwrap())
    };
    // Riddle is closed while the time passes.
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let app = App::open(config).unwrap();
    let ops = app.boot_with(false, Some(settings())).await.unwrap();
    app.runtime.set_writes(ProviderWrites::Allow);
    let dig = app.dig(&dig_id).unwrap();
    assert_eq!(
        app.list_scheduled().unwrap().len(),
        1,
        "the schedule survived the restart"
    );
    let before = send_calls(&app, &dig);
    assert!(ops.runner.run_until_idle(Duration::from_secs(60)).await);
    assert_eq!(send_calls(&app, &dig), before + 1, "the due job sent it");
    assert!(app.list_scheduled().unwrap().is_empty());
    let store = app.stores.dig(&dig.id).unwrap();
    assert!(repo::drafts::get(&store, &draft_id).unwrap().is_none());
    let index = app.stores.index();
    let rows = repo::activities::since(&index, &(chrono::Utc::now() - chrono::Duration::hours(1)))
        .unwrap();
    let sent = rows
        .iter()
        .find(|a| {
            a.action == "send_message"
                && a.id != scheduled_activity
                && a.result == ActivityResult::Ok
        })
        .expect("the job recorded the send");
    assert_eq!(
        sent.summary,
        "Sent 1 message that was waiting while Riddle was closed"
    );
    assert_eq!(sent.actor, Actor::User);
    assert!(
        sent.why.as_deref().unwrap().contains("Numbers"),
        "{:?}",
        sent.why
    );
    assert!(sent
        .provenance
        .as_ref()
        .unwrap()
        .note
        .as_deref()
        .unwrap()
        .contains(scheduled_activity.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}
