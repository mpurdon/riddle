//! Reading a Find and dealing with it are one gesture (`find_reading`):
//! closing a Find marks its mail read and undo puts both back; reading every
//! message of a Know Find closes it as read, and unread opens it again; a
//! Do Find stays open however often it is read; and the message rows name
//! their open Find so a list can close it where it is read.

use riddle_app::App;
use riddle_core::*;
use riddle_store::repo;
use serde_json::json;
use std::sync::Arc;

mod common;

async fn booted() -> (Arc<App>, Dig) {
    let (app, ops) = common::boot_scripted(true, |s| s.autonomy.default = Autonomy::Act).await;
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
    (app.clone(), app.dig(&dig.id).unwrap())
}

fn labels(app: &App, dig: &Dig, id: &MessageId) -> Vec<String> {
    repo::messages::labels_of(&app.stores.dig(&dig.id).unwrap(), id).unwrap()
}

fn unread(app: &App, dig: &Dig, id: &MessageId) -> bool {
    labels(app, dig, id).iter().any(|l| l == "UNREAD")
}

/// Unread received messages that no Find holds yet, so the test owns the
/// only Find on each.
fn unread_without_finds(app: &App, dig: &Dig, n: usize) -> Vec<Message> {
    let store = app.stores.dig(&dig.id).unwrap();
    let index = app.stores.index();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    let found: Vec<Message> = ids
        .iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .filter(|m| !m.is_sent && m.labels.iter().any(|l| l == "UNREAD"))
        .filter(|m| repo::finds::for_message(&index, &m.id).unwrap().is_empty())
        .take(n)
        .collect();
    assert_eq!(
        found.len(),
        n,
        "the fixture has {n} unread messages with no Find"
    );
    found
}

/// A Find of `find_type` over these messages (one identity, so the second
/// joins the first).
fn find_over(app: &App, dig: &Dig, ms: &[Message], find_type: FindType) -> Find {
    let finds = app
        .services
        .require::<riddle_app::domains::Domains>()
        .unwrap()
        .finds
        .clone();
    let key = format!("<test-{}@example.com>", ms[0].id);
    let mut id = None;
    for m in ms {
        let applied = finds
            .apply_proposal(&FindProposal {
                find_type,
                title: "Your statement is ready".into(),
                summary: "s".into(),
                priority: 50,
                reason: "r".into(),
                identity_key: key.clone(),
                due_at: None,
                snoozed_until: None,
                source: FindSource {
                    message_id: m.id.clone(),
                    thread_id: m.thread_id.clone(),
                    dig_id: dig.id.clone(),
                },
                confidence: Some(0.9),
                classification_id: None,
                trace_id: None,
                series: None,
                expires_at: None,
                notify: false,
                code: None,
            })
            .unwrap();
        id = Some(applied.find.id.clone());
    }
    finds.get(&id.unwrap()).unwrap()
}

fn find(app: &App, id: &FindId) -> Find {
    repo::finds::get(&app.stores.index(), id).unwrap().unwrap()
}

async fn invoke(app: &App, action: &str, args: serde_json::Value) -> ActionOutcome {
    app.runtime.invoke_as_user(action, args).await.unwrap()
}

async fn undo(app: &App, out: &ActionOutcome) {
    invoke(
        app,
        "undo_activity",
        json!({ "activityId": out.activity_id.clone().unwrap() }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolving_a_find_marks_its_mail_read_and_undo_puts_both_back() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    let f = find_over(&app, &dig, &ms, FindType::Do);

    let out = invoke(&app, "resolve_find", json!({ "findId": f.id })).await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Resolved);
    assert!(!unread(&app, &dig, &ms[0].id), "resolving read the mail");
    assert!(
        out.affected.iter().any(|e| e.kind == EntityKind::Message),
        "the outcome names the message, so the lists refresh"
    );

    undo(&app, &out).await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Open);
    assert!(unread(&app, &dig, &ms[0].id), "undo put the bold back");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dismissing_a_find_marks_its_mail_read_too() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    let f = find_over(&app, &dig, &ms, FindType::Know);
    invoke(&app, "dismiss_find", json!({ "findId": f.id })).await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Dismissed);
    assert!(!unread(&app, &dig, &ms[0].id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_every_message_of_a_know_find_closes_it_as_read_and_unread_opens_it_again() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 2);
    let f = find_over(&app, &dig, &ms, FindType::Know);
    assert_eq!(f.sources.len(), 2);

    // One of two read: there is more to know.
    invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[0].id] }),
    )
    .await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Open);

    let out = invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[1].id] }),
    )
    .await;
    let closed = find(&app, &f.id);
    assert_eq!(closed.status, FindStatus::Resolved);
    assert_eq!(closed.resolved_by, Some(ResolvedBy::Read));
    assert_eq!(out.result["findsDone"][0]["id"], json!(f.id));
    assert!(out.affected.iter().any(|e| e.kind == EntityKind::Find));
    assert!(out.summary.contains("1 Know Find done"), "{}", out.summary);

    // Unread is "come back to this".
    let out = invoke(
        &app,
        "mark_unread",
        json!({ "digId": dig.id, "messageIds": [ms[1].id] }),
    )
    .await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Open);
    assert_eq!(out.result["findsReopened"][0]["id"], json!(f.id));

    // Undoing the unread reads it again and closes the Find again.
    undo(&app, &out).await;
    assert!(!unread(&app, &dig, &ms[1].id));
    assert_eq!(find(&app, &f.id).resolved_by, Some(ResolvedBy::Read));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_the_read_that_closed_a_know_find_opens_it_again() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    let f = find_over(&app, &dig, &ms, FindType::Know);
    let out = invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[0].id] }),
    )
    .await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Resolved);
    undo(&app, &out).await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Open);
    assert!(unread(&app, &dig, &ms[0].id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_know_find_whose_mail_was_already_read_closes_when_it_is_read_again() {
    // Read on the phone: Gmail's read state synced in, the Find stayed
    // open, and the Finds pane says it has been read by marking it again.
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[0].id] }),
    )
    .await;
    let f = find_over(&app, &dig, &ms, FindType::Know);
    let out = invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[0].id] }),
    )
    .await;
    assert_eq!(out.result["marked"], 0, "nothing was bold");
    assert_eq!(find(&app, &f.id).resolved_by, Some(ResolvedBy::Read));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_a_do_find_leaves_it_open_since_reading_a_bill_does_not_pay_it() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    let f = find_over(&app, &dig, &ms, FindType::Do);
    let out = invoke(
        &app,
        "mark_read",
        json!({ "digId": dig.id, "messageIds": [ms[0].id] }),
    )
    .await;
    assert_eq!(find(&app, &f.id).status, FindStatus::Open);
    assert!(out.result.get("findsDone").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_row_names_its_open_find_until_the_find_closes() {
    let (app, dig) = booted().await;
    let ms = unread_without_finds(&app, &dig, 1);
    let f = find_over(&app, &dig, &ms, FindType::Do);
    let row = |app: &App| {
        app.list_messages(Some(&dig.id), &Default::default(), &PageRequest::default())
            .unwrap()
            .items
            .into_iter()
            .find(|r| r.id == ms[0].id)
            .expect("the row is on the first page")
    };
    assert_eq!(row(&app).find_id, Some(f.id.clone()));
    invoke(&app, "resolve_find", json!({ "findId": f.id })).await;
    assert_eq!(row(&app).find_id, None);
}
