//! What the Director is told when a proposal it made fails at Apply, and
//! which failures it is asked to repair.
//!
//! A proposal can be wrong in ways nobody sees until the person presses
//! Apply: an argument the model left out, a Mesh named where its id was
//! wanted, a thing that changed after the proposal was made. The person
//! used to see the error and the card vanish, and nothing else happened.
//! Now the failure goes back to the conversation that made the proposal as
//! a notice, the Director gets one turn to propose a corrected version,
//! and the new card says which one it replaces (30 Nov 2026).
//!
//! Only a proposal that was itself wrong is repaired: invalid arguments,
//! something not found, a conflict with what changed since. A refusal by
//! policy, an outage or a store fault is not the proposal's fault, and a
//! model asked to rewrite it would only guess. A repair of a repair is not
//! tried either: a second failure stops and says so, so a bad loop cannot
//! keep spending.

use riddle_core::{ProposalRecord, ProposalRevision};
use riddle_errors::ErrorKind;

/// The longest the failed proposal's arguments run in a notice.
const ARGS_LIMIT: usize = 2_000;

/// Whether a failure of this kind is the proposal's own fault, so a
/// corrected proposal could succeed.
pub fn repairable(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Invalid | ErrorKind::NotFound | ErrorKind::Conflict
    )
}

/// The failed proposal as its replacement will name it.
pub fn revision_of(failed: &ProposalRecord) -> ProposalRevision {
    ProposalRevision {
        pending_id: failed.proposal.id.clone(),
        summary: failed.proposal.summary.clone(),
        error: error_of(failed),
    }
}

fn error_of(failed: &ProposalRecord) -> String {
    failed
        .note
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "it failed without saying why".into())
}

/// The notice that starts a repair turn: what failed and how, then the
/// arguments it was made with. The first line is what the person reads.
pub fn notice(failed: &ProposalRecord) -> String {
    let mut args = serde_json::to_string(&failed.proposal.args).unwrap_or_default();
    if args.chars().count() > ARGS_LIMIT {
        args = args.chars().take(ARGS_LIMIT).collect::<String>() + "…";
    }
    format!(
        "Applying “{}” failed: {}\nThe proposal was {} with {}. It is no longer in Proposals; the Director is working on a corrected one.",
        failed.proposal.summary,
        error_of(failed),
        failed.proposal.action,
        args
    )
}

/// The notice when the corrected proposal failed too: no second repair.
pub fn gave_up(failed: &ProposalRecord) -> String {
    format!(
        "Applying the corrected “{}” failed too: {}\nThe Director has stopped trying. Adjust it yourself, or ask the Director again.",
        failed.proposal.summary,
        error_of(failed)
    )
}

/// A notice as the model reads it: marked as Riddle's, not the person's,
/// with what to do about it.
pub fn for_model(notice: &str) -> String {
    format!(
        "[A notice from Riddle, not words from the person]\n{notice}\n\
         If a corrected proposal is possible, work out what was wrong (look things up if you need to) and make it, \
         saying in one line that it replaces the one that failed. If it cannot be fixed, say why in a sentence or two \
         and propose nothing. If this notice says the Director stopped trying, do not propose again unless the person asks."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use riddle_core::{ConfirmationPolicy, PendingAction, Principal, ProposalOutcome};
    use serde_json::json;

    fn failed(note: Option<&str>, args: serde_json::Value) -> ProposalRecord {
        ProposalRecord {
            proposal: PendingAction {
                id: "pend_1".into(),
                action: "save_list".into(),
                args,
                real_arguments: json!({}),
                summary: "Save list banks".into(),
                confirmation: ConfirmationPolicy::Approval,
                reason: "approval".into(),
                principal: Principal::Director {
                    conversation_id: "conv_1".into(),
                    read_untrusted: false,
                },
                created_at: chrono::Utc::now(),
                revises: None,
            },
            conversation_id: Some("conv_1".into()),
            outcome: ProposalOutcome::Failed,
            note: note.map(str::to_string),
            activity_id: None,
            resolved_at: None,
        }
    }

    #[test]
    fn only_a_wrong_proposal_is_repaired_not_an_outage_or_a_refusal() {
        assert!(repairable(ErrorKind::Invalid));
        assert!(repairable(ErrorKind::NotFound));
        assert!(repairable(ErrorKind::Conflict));
        for kind in [
            ErrorKind::PolicyDenied,
            ErrorKind::Provider,
            ErrorKind::ProviderAuth,
            ErrorKind::ProviderRateLimited,
            ErrorKind::LlmUnavailable,
            ErrorKind::Store,
            ErrorKind::Internal,
            ErrorKind::BudgetExhausted,
            ErrorKind::NeedsConfirmation,
        ] {
            assert!(!repairable(kind), "{kind:?}");
        }
    }

    #[test]
    fn the_notice_leads_with_what_failed_and_carries_the_arguments() {
        let n = notice(&failed(Some("missing argument name"), json!({})));
        assert!(
            n.starts_with("Applying “Save list banks” failed: missing argument name\n"),
            "{n}"
        );
        assert!(n.contains("save_list with {}"), "{n}");
    }

    #[test]
    fn long_arguments_are_cut_in_the_notice() {
        let n = notice(&failed(Some("x"), json!({ "text": "a".repeat(5_000) })));
        assert!(n.chars().count() < 2_400, "{}", n.len());
        assert!(n.contains('…'));
    }

    #[test]
    fn a_failure_without_a_note_still_says_it_failed() {
        let r = revision_of(&failed(None, json!({})));
        assert_eq!(r.error, "it failed without saying why");
        assert_eq!(r.pending_id, "pend_1");
    }

    #[test]
    fn the_model_is_told_the_notice_is_not_the_persons_words() {
        let m = for_model("Applying “X” failed: y");
        assert!(m.starts_with("[A notice from Riddle, not words from the person]"));
        assert!(m.contains("propose nothing"));
    }
}
