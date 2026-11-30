//! Files on the way out (`docs/DAILY_DRIVER_PLAN.md` §6, §11): a forwarded
//! attachment is fetched once through the cache and goes out under its
//! original name; the 25 MB limit is refused with the reason the composer
//! shows; a deleted draft takes its files with it and the boot sweep
//! removes a directory no draft row owns; and an agent that names a local
//! path is refused before any pending row or file could hold it.

use riddle_agent::director::SendRequest;
use riddle_ai::scripted::ScriptedLlm;
use riddle_core::*;
use riddle_mail::DraftFiles;
use riddle_store::repo;
use serde_json::json;
use std::sync::Arc;

mod common;

async fn booted() -> (Arc<riddle_app::App>, Arc<riddle_app::ops::Ops>, Dig) {
    let (app, ops) = common::boot_scripted(false, |s| {
        s.autonomy.default = Autonomy::Act;
        s.compose.undo_send_seconds = 0;
    })
    .await;
    app.runtime.set_writes(ProviderWrites::Allow);
    let dig = common::fixture_dig_synced(
        &app,
        &ops,
        "Work",
        "matt@example.com",
        5,
        60,
        json!({ "privacy": "cloud_reasoning" }),
    )
    .await;
    (app, ops, dig)
}

/// A message with a real (non-inline) attachment.
fn with_pdf(app: &riddle_app::App, dig: &Dig) -> (Message, AttachmentMeta) {
    let store = app.stores.dig(&dig.id).unwrap();
    let ids = repo::messages::ids_since(
        &store,
        &(chrono::Utc::now() - chrono::Duration::days(3650)),
        10_000,
    )
    .unwrap();
    let m = ids
        .iter()
        .filter_map(|id| repo::messages::get(&store, &dig.id, id).unwrap())
        .find(|m| {
            m.attachments
                .iter()
                .any(|a| a.mime_type == "application/pdf")
        })
        .expect("the fixture has a message with a PDF");
    let pdf = m
        .attachments
        .iter()
        .find(|a| a.mime_type == "application/pdf")
        .cloned()
        .unwrap();
    (m, pdf)
}

fn provider_calls(app: &riddle_app::App, dig: &Dig, name: &str) -> u64 {
    app.services
        .require::<riddle_mail::registry::ProviderRegistry>()
        .unwrap()
        .fixture(&dig.id)
        .unwrap()
        .call_count(name)
}

async fn new_draft(app: &riddle_app::App, dig: &Dig, id: &str) -> Draft {
    let out = app
        .runtime
        .invoke_as_user(
            "create_draft",
            json!({"digId": dig.id, "draft": {
                "id": id,
                "to": [{"email": "priya@example.com"}],
                "subject": "The file",
                "bodyText": "Here it is."
            }}),
        )
        .await
        .unwrap();
    serde_json::from_value(out.result).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forwarded_attachment_is_fetched_once_and_sent_with_the_original_name() {
    let (app, _ops, dig) = booted().await;
    let (m, pdf) = with_pdf(&app, &dig);
    let before = provider_calls(&app, &dig, "get_attachment");
    let draft = new_draft(&app, &dig, "draft-fwd").await;
    let out = app
        .runtime
        .invoke_as_user(
            "add_draft_attachment",
            json!({"digId": dig.id, "draftId": draft.id, "source": {
                "kind": "forwarded", "messageId": m.id, "attachmentId": pdf.provider_id,
            }}),
        )
        .await
        .unwrap();
    let attached: DraftAttachment =
        serde_json::from_value(out.result["attachment"].clone()).unwrap();
    assert_eq!(attached.filename, pdf.filename);
    assert_eq!(attached.mime_type, "application/pdf");
    assert_eq!(attached.size_bytes, pdf.size_bytes);
    assert!(out.summary.starts_with("Attached "), "{}", out.summary);
    // The mirror after the add (inside the throttle window) stayed local:
    // nothing fetched yet.
    assert_eq!(provider_calls(&app, &dig, "get_attachment"), before);
    let stored = app.get_draft(&dig.id, &draft.id).unwrap();
    assert_eq!(stored.attachments.len(), 1);

    let sent = app
        .runtime
        .invoke_as_user(
            "send_message",
            json!({"digId": dig.id, "draftId": draft.id}),
        )
        .await
        .unwrap();
    assert_eq!(
        provider_calls(&app, &dig, "get_attachment"),
        before + 1,
        "the mirror before the send and the send itself read the cache once"
    );
    let message_id: MessageId = serde_json::from_value(sent.result["messageId"].clone()).unwrap();
    let store = app.stores.dig(&dig.id).unwrap();
    let gone_out = repo::messages::get(&store, &dig.id, &message_id)
        .unwrap()
        .unwrap();
    assert!(gone_out.is_sent);
    assert_eq!(gone_out.attachments.len(), 1);
    assert_eq!(gone_out.attachments[0].filename, pdf.filename);
    assert_eq!(gone_out.attachments[0].mime_type, "application/pdf");
    assert!(
        gone_out.attachments[0].size_bytes > 0,
        "the bytes went: {:?}",
        gone_out.attachments[0]
    );
    assert!(repo::drafts::get(&store, &draft.id).unwrap().is_none());
    let files = app.services.require::<DraftFiles>().unwrap();
    assert!(!files.dir(&draft.id).exists(), "a sent draft's files go");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_total_over_the_limit_is_refused_with_the_reason() {
    let (app, _ops, dig) = booted().await;
    let (mut m, mut pdf) = with_pdf(&app, &dig);
    // The provider says the part is 20 MB; nothing is fetched to check.
    pdf.size_bytes = 20 * 1024 * 1024;
    m.attachments = vec![pdf.clone()];
    let store = app.stores.dig(&dig.id).unwrap();
    repo::messages::upsert(&store, &m).unwrap();
    let draft = new_draft(&app, &dig, "draft-big").await;
    let source = json!({"kind": "forwarded", "messageId": m.id, "attachmentId": pdf.provider_id});
    app.runtime
        .invoke_as_user(
            "add_draft_attachment",
            json!({"digId": dig.id, "draftId": draft.id, "source": source}),
        )
        .await
        .unwrap();
    let err = app
        .runtime
        .invoke_as_user(
            "add_draft_attachment",
            json!({"digId": dig.id, "draftId": draft.id, "source": source}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
    assert_eq!(
        err.message,
        "Attachments total 40 MB; Gmail's limit is 25 MB"
    );
    assert_eq!(
        app.get_draft(&dig.id, &draft.id).unwrap().attachments.len(),
        1,
        "the refused file was not added"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_draft_removes_its_files_and_a_sweep_removes_orphans() {
    let (app, _ops, dig) = booted().await;
    let files = app.services.require::<DraftFiles>().unwrap();
    let draft = new_draft(&app, &dig, "draft-local").await;
    let src = files.root().join("to-attach.txt");
    std::fs::create_dir_all(files.root()).unwrap();
    std::fs::write(&src, b"hello from the mac").unwrap();
    let out = app
        .runtime
        .invoke_as_user(
            "add_draft_attachment",
            json!({"digId": dig.id, "draftId": draft.id, "source": {"kind": "local", "path": src.to_string_lossy()}}),
        )
        .await
        .unwrap();
    let attached: DraftAttachment =
        serde_json::from_value(out.result["attachment"].clone()).unwrap();
    assert_eq!(attached.filename, "to-attach.txt");
    assert_eq!(attached.mime_type, "text/plain");
    assert_eq!(attached.size_bytes, 18);
    let copy = files.path(&draft.id, &attached.id);
    assert!(copy.is_file(), "the bytes are copied in at add time");
    // The original can go; the draft keeps its copy.
    std::fs::remove_file(&src).unwrap();

    // Remove keeps the bytes until the draft goes, so Undo can put it back.
    let removed = app
        .runtime
        .invoke_as_user(
            "remove_draft_attachment",
            json!({"digId": dig.id, "draftId": draft.id, "attachmentId": attached.id}),
        )
        .await
        .unwrap();
    assert!(app
        .get_draft(&dig.id, &draft.id)
        .unwrap()
        .attachments
        .is_empty());
    assert!(copy.is_file());
    app.runtime
        .invoke_as_user(
            "undo_activity",
            json!({"activityId": removed.activity_id.unwrap()}),
        )
        .await
        .unwrap();
    assert_eq!(
        app.get_draft(&dig.id, &draft.id).unwrap().attachments[0].id,
        attached.id,
        "undo attached it again from the kept bytes"
    );

    app.runtime
        .invoke_as_user(
            "delete_draft",
            json!({"digId": dig.id, "draftId": draft.id}),
        )
        .await
        .unwrap();
    assert!(
        !files.dir(&draft.id).exists(),
        "delete removed the directory"
    );

    // An orphan directory from a crash goes at boot; a live draft's stays.
    let live = new_draft(&app, &dig, "draft-live").await;
    std::fs::create_dir_all(files.dir(&live.id)).unwrap();
    std::fs::write(files.dir(&live.id).join("a"), b"x").unwrap();
    std::fs::create_dir_all(files.dir("draft-orphan")).unwrap();
    std::fs::write(files.dir("draft-orphan").join("a"), b"x").unwrap();
    app.sweep_draft_files(&files);
    assert!(!files.dir("draft-orphan").exists());
    assert!(files.dir(&live.id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_names_a_local_attachment_path_is_refused_before_pending() {
    let (app, _ops, dig) = booted().await;
    let llm = Arc::new(ScriptedLlm::new(vec![]));
    let ai = app.attach_ai_with(
        &riddle_app::ops::ai_config(&riddle_settings::Settings::dev_defaults()),
        Some(llm.clone()),
    );
    let files = app.services.require::<DraftFiles>().unwrap();
    let path = files.root().join("secret.txt");
    std::fs::create_dir_all(files.root()).unwrap();
    std::fs::write(&path, b"not for the model").unwrap();
    llm.push(ScriptedLlm::tool_call(
        "create_draft",
        json!({ "digId": dig.id, "draft": {
            "id": "draft-agent",
            "to": [{ "email": "priya@example.com" }],
            "subject": "Sending you a file",
            "bodyText": "Attached."
        }}),
    ));
    llm.push(ScriptedLlm::tool_call(
        "add_draft_attachment",
        json!({ "digId": dig.id, "draftId": "draft-agent", "source": { "kind": "local", "path": path.to_string_lossy() } }),
    ));
    llm.push(ScriptedLlm::text("I cannot attach a local file."));
    let cid = ai
        .director
        .send_and_wait(SendRequest {
            message: "Send Priya the file at that path".into(),
            dig_ids: vec![dig.id.clone()],
            ..Default::default()
        })
        .await
        .unwrap();
    let index = app.stores.index();
    let conv = repo::conversations::get(&index, &cid).unwrap().unwrap();
    let calls: Vec<&ToolCall> = conv
        .turns
        .iter()
        .flat_map(|t| t.tool_calls.iter())
        .collect();
    let created = calls.iter().find(|c| c.action == "create_draft").unwrap();
    assert!(created.ok, "{created:?}");
    let add = calls
        .iter()
        .find(|c| c.action == "add_draft_attachment")
        .unwrap();
    assert!(!add.ok, "{add:?}");
    assert!(
        add.summary.contains("invalid"),
        "refused as invalid: {}",
        add.summary
    );
    assert!(
        add.args["source"]["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("[redacted")),
        "the path is never kept in the record: {:?}",
        add.args
    );
    assert_eq!(add.args["source"]["kind"], "local");
    assert!(
        repo::pending::list_pending(&index).unwrap().is_empty(),
        "no pending row stored the path"
    );
    assert!(
        !files.dir("draft-agent").exists(),
        "no file was copied for the agent"
    );
    assert!(app
        .get_draft(&dig.id, "draft-agent")
        .unwrap()
        .attachments
        .is_empty());

    // By reference it works, at Act, without a prompt.
    let (m, pdf) = with_pdf(&app, &dig);
    let out = app
        .runtime
        .invoke(ActionInvocation {
            action: "add_draft_attachment".into(),
            args: json!({"digId": dig.id, "draftId": "draft-agent", "source": {
                "kind": "forwarded", "messageId": m.id, "attachmentId": pdf.provider_id,
            }}),
            principal: Principal::Director {
                conversation_id: cid.clone(),
                read_untrusted: true,
            },
            dig_id: Some(dig.id.clone()),
            idempotency_key: None,
            confirmed: false,
            pending_id: None,
        })
        .await
        .unwrap();
    assert!(out.activity_id.is_some());
    assert_eq!(
        app.get_draft(&dig.id, "draft-agent").unwrap().attachments[0].filename,
        pdf.filename
    );
}
