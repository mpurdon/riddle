//! The fast per-message actions (`docs/DAILY_DRIVER_PLAN.md` §3): read,
//! unread, star, trash, spam and not spam. Each writes the store at once so
//! the row changes under the key, queues Gmail's label change in the outbox,
//! and undoes to what each message had. Trash and spam are Gmail's; Spoil
//! and Contamination stay Riddle's. Report spam is a correction, and
//! Riddle's own `SPAM` write echoing back is not a second one.

use riddle_app::App;
use riddle_core::*;
use riddle_mail::MailProvider;
use riddle_store::repo;
use riddle_sync::engine::CancelFlag;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

mod common;

async fn booted(autonomy: Autonomy) -> (Arc<App>, Arc<riddle_app::ops::Ops>, Dig) {
    let (app, ops) = common::boot_scripted(true, |s| s.autonomy.default = autonomy).await;
    let dig = common::fixture_dig_synced(
        &app,
        &ops,
        "Work",
        "me@example.com",
        5,
        40,
        json!({ "projection": "full" }),
    )
    .await;
    let dig = app.dig(&dig.id).unwrap();
    let store = app.stores.dig(&dig.id).unwrap();
    for _ in 0..20 {
        if repo::messages::unclassified_count(&store).unwrap() == 0 {
            break;
        }
        app.sift_pass(&dig, 500, None).await.unwrap();
    }
    (app, ops, dig)
}

fn labels(app: &App, dig: &Dig, id: &MessageId) -> Vec<String> {
    repo::messages::labels_of(&app.stores.dig(&dig.id).unwrap(), id).unwrap()
}

fn has(labels: &[String], l: &str) -> bool {
    labels.iter().any(|x| x == l)
}

fn pending(app: &App, dig: &Dig) -> u64 {
    repo::outbox::pending_count(&app.stores.dig(&dig.id).unwrap()).unwrap()
}

/// A received, unread inbox message nobody protects.
fn an_unread_inbox_message(app: &App, dig: &Dig) -> Message {
    let store = app.stores.dig(&dig.id).unwrap();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    ids.iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .find(|m| !m.is_sent && has(&m.labels, "INBOX") && has(&m.labels, "UNREAD"))
        .expect("the fixture has unread inbox mail")
}

/// An unread inbox message whose current decision is not Contamination.
fn an_unread_inbox_message_decided_as_not_contamination(app: &App, dig: &Dig) -> Message {
    let store = app.stores.dig(&dig.id).unwrap();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    ids.iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .find(|m| {
            !m.is_sent
                && has(&m.labels, "INBOX")
                && has(&m.labels, "UNREAD")
                && repo::classifications::current(&store, &m.id)
                    .unwrap()
                    .is_some_and(|k| k.disposition.kind() != DispositionKind::Contamination)
        })
        .expect("the fixture has decided, unread inbox mail that is not Contamination")
}

async fn provider_labels(app: &App, dig: &Dig, provider_id: &str) -> Vec<String> {
    let provider = app
        .services
        .require::<riddle_mail::registry::ProviderRegistry>()
        .unwrap()
        .fixture(&dig.id)
        .unwrap();
    provider
        .get_message(provider_id, riddle_mail::Detail::Metadata)
        .await
        .unwrap()
        .labels
}

async fn undo(app: &App, activity_id: &ActivityId) {
    app.runtime
        .invoke_as_user("undo_activity", json!({ "activityId": activity_id }))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn marking_read_writes_the_store_at_once_queues_gmail_and_undo_marks_it_unread_again() {
    let (app, _ops, dig) = booted(Autonomy::Act).await;
    let m = an_unread_inbox_message(&app, &dig);
    let queued_before = pending(&app, &dig);
    let out = app
        .runtime
        .invoke_as_user(
            "mark_read",
            json!({ "digId": dig.id, "messageIds": [m.id] }),
        )
        .await
        .unwrap();
    assert_eq!(out.result["marked"], 1);
    assert!(!has(&labels(&app, &dig, &m.id), "UNREAD"), "read at once");
    assert_eq!(
        pending(&app, &dig),
        queued_before + 1,
        "one Gmail write queued"
    );

    undo(&app, &out.activity_id.unwrap()).await;
    assert!(has(&labels(&app, &dig, &m.id), "UNREAD"), "unread again");

    // Unread, then starred, each undoable to the state the message had.
    let out = app
        .runtime
        .invoke_as_user(
            "star_messages",
            json!({ "digId": dig.id, "messageIds": [m.id], "starred": true }),
        )
        .await
        .unwrap();
    assert!(has(&labels(&app, &dig, &m.id), "STARRED"));
    undo(&app, &out.activity_id.unwrap()).await;
    assert!(!has(&labels(&app, &dig, &m.id), "STARRED"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trash_then_undo_puts_the_message_back_in_the_inbox_with_its_labels() {
    let (app, _ops, dig) = booted(Autonomy::Act).await;
    app.runtime.arm(true);
    let m = an_unread_inbox_message(&app, &dig);
    let before = m.labels.clone();
    let out = app
        .runtime
        .invoke_as_user(
            "move_to_trash",
            json!({ "digId": dig.id, "messageIds": [m.id] }),
        )
        .await
        .unwrap();
    let now = labels(&app, &dig, &m.id);
    assert!(has(&now, "TRASH") && !has(&now, "INBOX"), "{now:?}");

    // The at-once store write is not a conflict when the outbox applies.
    app.projection_pass(&dig).await.unwrap();
    let live = provider_labels(&app, &dig, &m.provider_id).await;
    assert!(
        has(&live, "TRASH") && !has(&live, "INBOX"),
        "Gmail followed: {live:?}"
    );

    undo(&app, &out.activity_id.unwrap()).await;
    let restored = labels(&app, &dig, &m.id);
    assert!(
        has(&restored, "INBOX") && !has(&restored, "TRASH"),
        "{restored:?}"
    );
    app.projection_pass(&dig).await.unwrap();
    let live = provider_labels(&app, &dig, &m.provider_id).await;
    let mut want: Vec<String> = before.clone();
    want.sort();
    let mut got = live.clone();
    got.sort();
    assert_eq!(got, want, "Gmail has the labels it had");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_spam_records_one_correction_and_its_own_echo_is_not_a_second_one() {
    let (app, _ops, dig) = booted(Autonomy::Act).await;
    app.runtime.arm(true);
    let store = app.stores.dig(&dig.id).unwrap();
    let m = an_unread_inbox_message(&app, &dig);
    let corrections_before = repo::corrections::for_message(&store, &m.id).unwrap().len();
    let out = app
        .runtime
        .invoke_as_user(
            "report_spam",
            json!({ "digId": dig.id, "messageIds": [m.id] }),
        )
        .await
        .unwrap();
    let k = repo::classifications::current(&store, &m.id)
        .unwrap()
        .unwrap();
    assert_eq!(k.disposition.kind(), DispositionKind::Contamination);
    assert_eq!(k.mechanism, DecisionMechanism::User);
    let corrections = repo::corrections::for_message(&store, &m.id).unwrap();
    assert_eq!(corrections.len(), corrections_before + 1, "one correction");
    let now = labels(&app, &dig, &m.id);
    assert!(has(&now, "SPAM") && !has(&now, "INBOX"), "{now:?}");

    // Gmail gets the SPAM write; the echo that comes back is Riddle's own.
    app.projection_pass(&dig).await.unwrap();
    assert!(has(
        &provider_labels(&app, &dig, &m.provider_id).await,
        "SPAM"
    ));
    let cancel = CancelFlag::new();
    app.sync_pass(&dig, &cancel, &mut |_| {}).await.unwrap();
    app.sift_pass(&dig, 500, None).await.unwrap();
    let after = repo::classifications::current(&store, &m.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.id, k.id,
        "the user's decision stands; nothing re-sifted it"
    );
    assert_eq!(
        repo::corrections::for_message(&store, &m.id).unwrap().len(),
        corrections_before + 1,
        "the echo taught nothing new"
    );

    // Undo retracts the correction and the label.
    let activity_id = out.activity_id.clone().unwrap();
    undo(&app, &activity_id).await;
    let restored = labels(&app, &dig, &m.id);
    assert!(
        has(&restored, "INBOX") && !has(&restored, "SPAM"),
        "{restored:?}"
    );
    let report = repo::corrections::for_message(&store, &m.id)
        .unwrap()
        .into_iter()
        .find(|c| c.activity_id.as_ref() == Some(&activity_id))
        .expect("the report's correction");
    assert!(report.retracted_at.is_some(), "retracted by the undo");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_spam_lifts_the_verdict_even_on_a_message_you_reported_and_undo_puts_it_back() {
    let (app, ops, dig) = booted(Autonomy::Act).await;
    app.runtime.arm(true);
    let store = app.stores.dig(&dig.id).unwrap();
    // A message Sift decided as something other than Contamination, so the
    // decision after "Not spam" is that one again, not a gate's.
    let m = an_unread_inbox_message_decided_as_not_contamination(&app, &dig);
    app.runtime
        .invoke_as_user(
            "report_spam",
            json!({ "digId": dig.id, "messageIds": [m.id] }),
        )
        .await
        .unwrap();
    let reported = repo::classifications::current(&store, &m.id)
        .unwrap()
        .unwrap();
    assert_eq!(reported.disposition.kind(), DispositionKind::Contamination);

    let out = app
        .runtime
        .invoke_as_user("not_spam", json!({ "digId": dig.id, "messageIds": [m.id] }))
        .await
        .unwrap();
    let now = labels(&app, &dig, &m.id);
    assert!(has(&now, "INBOX") && !has(&now, "SPAM"), "{now:?}");
    assert_eq!(
        out.result["redecided"], 1,
        "the user's own report is retired too"
    );
    // The re-decision is a queued Sift job; let the runner do it rather than
    // a second pass beside it.
    assert!(ops.runner.run_until_idle(Duration::from_secs(120)).await);
    let again = repo::classifications::current(&store, &m.id)
        .unwrap()
        .expect("decided again");
    assert_ne!(again.id, reported.id);
    assert_ne!(again.disposition.kind(), DispositionKind::Contamination);

    undo(&app, &out.activity_id.unwrap()).await;
    assert!(ops.runner.run_until_idle(Duration::from_secs(120)).await);
    let back = labels(&app, &dig, &m.id);
    assert!(has(&back, "SPAM") && !has(&back, "INBOX"), "{back:?}");
    let k = repo::classifications::current(&store, &m.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        k.disposition.kind(),
        DispositionKind::Contamination,
        "the report is back"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn over_two_hundred_messages_ask_with_the_count_and_an_agent_needs_trusted_for_trash() {
    let (app, _ops, dig) = booted(Autonomy::Act).await;
    let ids: Vec<String> = (0..201).map(|i| format!("m{i}")).collect();
    let err = app
        .runtime
        .invoke(ActionInvocation {
            action: "mark_read".into(),
            args: json!({ "digId": dig.id, "messageIds": ids }),
            principal: Principal::User,
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            confirmed: false,
            pending_id: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind, riddle_errors::ErrorKind::NeedsConfirmation);
    let pending: PendingAction = serde_json::from_value(err.detail.unwrap()).unwrap();
    assert_eq!(pending.confirmation, ConfirmationPolicy::TwoStep);
    assert_eq!(pending.real_arguments["count"], 201);
    assert!(
        pending.summary.contains("201 messages"),
        "{}",
        pending.summary
    );

    // The Director at Act marks read unprompted but proposes a trash.
    let m = an_unread_inbox_message(&app, &dig);
    let director = || Principal::Director {
        conversation_id: "conv_1".into(),
        read_untrusted: true,
    };
    let out = app
        .runtime
        .invoke(ActionInvocation {
            action: "mark_read".into(),
            args: json!({ "digId": dig.id, "messageIds": [m.id] }),
            principal: director(),
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            confirmed: false,
            pending_id: None,
        })
        .await
        .unwrap();
    assert_eq!(out.result["marked"], 1);
    let err = app
        .runtime
        .invoke(ActionInvocation {
            action: "move_to_trash".into(),
            args: json!({ "digId": dig.id, "messageIds": [m.id] }),
            principal: director(),
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            confirmed: false,
            pending_id: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind, riddle_errors::ErrorKind::NeedsConfirmation);
    assert!(
        has(&labels(&app, &dig, &m.id), "INBOX"),
        "proposed, not done"
    );
}
