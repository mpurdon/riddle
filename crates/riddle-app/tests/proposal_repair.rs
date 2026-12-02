//! A Director proposal that cannot apply is caught when it is made, and one
//! that fails at Apply anyway goes back to the Director to repair.
//!
//! On 29 and 30 Nov 2026 five proposals failed when the person pressed
//! Apply: `save_list` with no arguments three times, and `set_mesh_status`
//! with a Mesh's name for its id twice. Each card vanished with an error
//! and nothing else happened. The scripted model plays the Director, so
//! these tests are about the hand-off, not the prose.

use riddle_ai::scripted::ScriptedLlm;
use riddle_app::App;
use riddle_core::*;
use riddle_errors::ErrorKind;
use riddle_store::repo;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

mod common;

const CONV: &str = "conv_repair";

fn director() -> Principal {
    Principal::Director {
        conversation_id: CONV.into(),
        read_untrusted: true,
    }
}

fn propose(action: &str, args: serde_json::Value) -> ActionInvocation {
    ActionInvocation {
        action: action.into(),
        args,
        principal: director(),
        dig_id: None,
        idempotency_key: None,
        confirmed: false,
        pending_id: None,
    }
}

/// The person presses Apply on a pending proposal.
fn apply(p: &PendingAction) -> ActionInvocation {
    ActionInvocation {
        action: p.action.clone(),
        args: p.args.clone(),
        principal: Principal::User,
        dig_id: None,
        idempotency_key: None,
        confirmed: true,
        pending_id: Some(p.id.clone()),
    }
}

/// A Director proposal put straight into the store, the way one made
/// before validation existed (or made stale since) would be waiting.
fn waiting(
    app: &App,
    id: &str,
    action: &str,
    args: serde_json::Value,
    revises: Option<ProposalRevision>,
) -> PendingAction {
    let p = PendingAction {
        id: id.into(),
        action: action.into(),
        args: args.clone(),
        real_arguments: args,
        summary: format!("Save list ({id})"),
        confirmation: ConfirmationPolicy::Approval,
        reason: "approval".into(),
        principal: director(),
        created_at: chrono::Utc::now(),
        revises,
    };
    repo::pending::put_pending(&app.stores.index(), &p).unwrap();
    p
}

/// Booted with the repair listener but not the other background work (its
/// model health probe would take the scripted answers), the scripted model
/// attached as the Director's, and an empty conversation.
async fn ready() -> (
    Arc<App>,
    Arc<riddle_app::ops::Ops>,
    Arc<ScriptedLlm>,
    Arc<riddle_app::ai::AiServices>,
) {
    let (app, ops) = common::boot_scripted(false, |_| {}).await;
    app.runtime.arm(true);
    app.watch_failed_proposals();
    let llm = Arc::new(ScriptedLlm::new(vec![]));
    let ai = app.attach_ai_with(
        &riddle_app::ops::ai_config(&riddle_settings::Settings::dev_defaults()),
        Some(llm.clone()),
    );
    let now = chrono::Utc::now();
    repo::conversations::upsert(
        &app.stores.index(),
        &Conversation {
            id: CONV.into(),
            title: "Lists".into(),
            turns: vec![],
            read_untrusted: true,
            dig_ids: vec![],
            model_id: None,
            prompt_version: None,
            created_at: now,
            updated_at: now,
            allowance: None,
        },
    )
    .unwrap();
    (app, ops, llm, ai)
}

/// Wait for the repair to reach a stage other than Started.
async fn repair_outcome(rx: &mut tokio::sync::broadcast::Receiver<RiddleEvent>) -> RepairStage {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(RiddleEvent::DirectorRepair { stage, .. }) = rx.recv().await {
                if stage != RepairStage::Started {
                    return stage;
                }
            }
        }
    })
    .await
    .expect("the repair finished")
}

fn conversation(app: &App) -> Conversation {
    repo::conversations::get(&app.stores.index(), &CONV.into())
        .unwrap()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_list_proposal_with_no_arguments_is_refused_before_it_becomes_a_card() {
    let (app, _ops) = common::boot_scripted(false, |_| {}).await;
    app.runtime.arm(true);
    let e = app
        .runtime
        .invoke(propose("save_list", json!({})))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Invalid, "{e:?}");
    assert_eq!(e.message, "missing argument name");
    let e = app
        .runtime
        .invoke(propose("save_list", json!({ "name": "banks" })))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Invalid, "{e:?}");
    assert!(
        e.message.starts_with("missing argument entries"),
        "{}",
        e.message
    );
    assert!(repo::pending::list_pending(&app.stores.index())
        .unwrap()
        .is_empty());

    // With its arguments it is a proposal, as before.
    let e = app
        .runtime
        .invoke(propose(
            "save_list",
            json!({ "name": "banks", "entries": ["bank.example"] }),
        ))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsConfirmation, "{e:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mesh_named_where_its_id_belongs_is_refused_with_the_id_to_use() {
    let (app, _ops) = common::boot_scripted(false, |_| {}).await;
    app.runtime.arm(true);
    let mesh = common::install_mesh(
        &app,
        "Mesh: Government\nPriority: 60\nROUTES\nIF invoice@v1 > .80\n    → Find: Pay",
        MeshStatus::Shadow,
    );
    let e = app
        .runtime
        .invoke(propose(
            "set_mesh_status",
            json!({ "meshId": "Government", "status": "active" }),
        ))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert_eq!(
        e.message,
        format!(
            "no Mesh has the id Government; the Mesh named Government has the id {}",
            mesh.id
        )
    );
    assert!(repo::pending::list_pending(&app.stores.index())
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_director_hears_a_missing_argument_in_its_own_turn_and_proposes_again() {
    let (app, _ops, llm, ai) = ready().await;
    llm.push(ScriptedLlm::tool_call("save_list", json!({})));
    llm.push(ScriptedLlm::tool_call(
        "save_list",
        json!({ "name": "banks", "entries": ["bank.example"] }),
    ));
    llm.push(ScriptedLlm::text("A banks list is ready to save."));
    ai.director
        .send_and_wait(riddle_agent::director::SendRequest {
            conversation_id: Some(CONV.into()),
            message: "Make a banks list".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let conv = conversation(&app);
    let calls: Vec<&ToolCall> = conv
        .turns
        .iter()
        .flat_map(|t| t.tool_calls.iter())
        .collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(!calls[0].ok, "{:?}", calls[0]);
    assert_eq!(calls[0].summary, "save_list failed: invalid");
    assert!(
        calls[1].ok && calls[1].summary.starts_with("proposed"),
        "{:?}",
        calls[1]
    );
    // What the model was told about the first call.
    let second_request = &llm.requests()[1];
    let told = serde_json::to_string(&second_request.messages).unwrap();
    assert!(told.contains("missing arguments name, entries"), "{told}");
    assert_eq!(
        repo::pending::list_pending(&app.stores.index())
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_that_fails_at_apply_is_repaired_and_the_new_card_names_the_one_it_replaces() {
    let (app, _ops, llm, _ai) = ready().await;
    let index = app.stores.index();
    let stale = waiting(&app, "pend_stale", "save_list", json!({}), None);
    llm.push(ScriptedLlm::tool_call(
        "save_list",
        json!({ "name": "banks", "entries": ["bank.example"] }),
    ));
    llm.push(ScriptedLlm::text(
        "Corrected: this replaces the list that failed.",
    ));
    let mut rx = app.events.subscribe();

    let e = app.runtime.invoke(apply(&stale)).await.unwrap_err();
    assert_eq!(e.message, "missing argument name");
    assert_eq!(
        repair_outcome(&mut rx).await,
        RepairStage::Proposed { count: 1 }
    );

    // The failed one is gone and recorded as failed; the new one says what it replaces.
    let record = repo::pending::get_proposal(&index, "pend_stale")
        .unwrap()
        .unwrap();
    assert_eq!(record.outcome, ProposalOutcome::Failed);
    let pending = repo::pending::list_pending(&index).unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].action, "save_list");
    assert_eq!(
        pending[0].revises,
        Some(ProposalRevision {
            pending_id: "pend_stale".into(),
            summary: "Save list (pend_stale)".into(),
            error: "missing argument name".into(),
        })
    );
    // The record keeps the mark too.
    let new_record = repo::pending::get_proposal(&index, &pending[0].id)
        .unwrap()
        .unwrap();
    assert!(new_record.proposal.revises.is_some());

    // The conversation shows the notice, then the Director's answer.
    let conv = conversation(&app);
    let roles: Vec<TurnRole> = conv.turns.iter().map(|t| t.role).collect();
    assert_eq!(roles, vec![TurnRole::Notice, TurnRole::Director]);
    assert!(
        conv.turns[0]
            .content
            .starts_with("Applying “Save list (pend_stale)” failed: missing argument name\n"),
        "{}",
        conv.turns[0].content
    );
    // The model read the notice as Riddle's, not the person's.
    let told = serde_json::to_string(&llm.requests()[0].messages).unwrap();
    assert!(
        told.contains("A notice from Riddle, not words from the person"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repair_that_fails_too_is_not_repaired_again() {
    let (app, _ops, llm, _ai) = ready().await;
    let revision = ProposalRevision {
        pending_id: "pend_first".into(),
        summary: "Save list (pend_first)".into(),
        error: "missing argument name".into(),
    };
    let repaired = waiting(&app, "pend_second", "save_list", json!({}), Some(revision));
    let mut rx = app.events.subscribe();

    app.runtime.invoke(apply(&repaired)).await.unwrap_err();
    assert_eq!(
        repair_outcome(&mut rx).await,
        RepairStage::NeedsYou {
            reason: "the corrected proposal failed too".into()
        }
    );
    assert_eq!(llm.calls(), 0, "no model call for a second repair");
    let conv = conversation(&app);
    assert_eq!(conv.turns.len(), 1);
    assert_eq!(conv.turns[0].role, TurnRole::Notice);
    assert!(conv.turns[0]
        .content
        .starts_with("Applying the corrected “Save list (pend_second)” failed too"));
    assert!(repo::pending::list_pending(&app.stores.index())
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_that_is_not_the_proposals_fault_asks_nothing_of_the_director() {
    let (app, _ops, llm, ai) = ready().await;
    let p = waiting(&app, "pend_outage", "save_list", json!({}), None);
    let record = ProposalRecord {
        proposal: p,
        conversation_id: Some(CONV.into()),
        outcome: ProposalOutcome::Failed,
        note: Some("Gmail did not answer".into()),
        activity_id: None,
        resolved_at: None,
    };
    for kind in [
        ErrorKind::Provider,
        ErrorKind::PolicyDenied,
        ErrorKind::Store,
    ] {
        let start = ai.director.repair_and_wait(&record, kind).await.unwrap();
        assert_eq!(
            start,
            riddle_agent::director::RepairStart::NotRepairable,
            "{kind:?}"
        );
    }
    assert_eq!(llm.calls(), 0);
    assert!(conversation(&app).turns.is_empty());
}
