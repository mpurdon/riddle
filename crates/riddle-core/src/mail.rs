//! Provider-shaped mail entities. Gmail concepts are preserved rather than
//! flattened to IMAP (`ARCHITECTURE.md` §16); Riddle's own understanding lives
//! in `classification`, `find` and friends, never here (§14).

use crate::ids::{DigId, MessageId, ThreadId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Address {
    pub email: String,
    pub name: Option<String>,
}

impl Address {
    pub fn new(email: impl Into<String>, name: Option<&str>) -> Self {
        Self {
            email: email.into().to_lowercase(),
            name: name.map(|s| s.to_string()),
        }
    }
    pub fn domain(&self) -> &str {
        self.email.rsplit_once('@').map(|(_, d)| d).unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AttachmentMeta {
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    /// Provider attachment id, for lazy fetch.
    pub provider_id: Option<String>,
    pub content_id: Option<String>,
}

/// An attachment fetched to the cache directory (`fetch_attachment`): where
/// its bytes are, for Open, Quick Look and Save. `cached` says the second
/// open read no provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FetchedAttachment {
    pub message_id: MessageId,
    pub attachment_id: String,
    /// The name the message gave it, for display and for Save.
    pub filename: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// The file on disk, under the cache directory with a sanitised name.
    pub path: String,
    pub cached: bool,
}

/// Provider-level authentication results parsed from headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AuthVerdict {
    Pass,
    Fail,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AuthenticationResults {
    pub spf: AuthVerdict,
    pub dkim: AuthVerdict,
    pub dmarc: AuthVerdict,
}

/// Provider headers Riddle keeps in `MessageHeaders::extra` so Meshes can
/// test them with `header <Name>`. Metadata fetches name headers
/// explicitly, so a header not listed here never arrives.
pub const KEPT_HEADERS: &[&str] = &["X-GitHub-Reason", "X-GitHub-Sender", "X-GitHub-Severity"];

/// The headers Sift reads. Kept as a struct, not a map, so the deterministic
/// facts vocabulary is checkable at compile time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MessageHeaders {
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub list_id: Option<String>,
    pub list_unsubscribe: Option<String>,
    pub precedence: Option<String>,
    pub auto_submitted: Option<String>,
    pub reply_to: Option<Address>,
    pub authentication: AuthenticationResults,
    /// Headers kept for rules beyond the fixed ones above (`KEPT_HEADERS`),
    /// keyed lowercase. GitHub states what a notification is about in
    /// `X-GitHub-Reason`; without it a rule had to ask a Signal.
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub extra: std::collections::BTreeMap<String, String>,
}

/// A message as synced from the provider, with bodies fetched lazily.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Message {
    pub id: MessageId,
    pub dig_id: DigId,
    pub thread_id: ThreadId,
    pub provider_id: String,
    pub subject: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub date: DateTime<Utc>,
    pub snippet: String,
    /// Provider labels verbatim (INBOX, SENT, CATEGORY_PROMOTIONS, user labels).
    pub labels: Vec<String>,
    pub headers: MessageHeaders,
    pub attachments: Vec<AttachmentMeta>,
    pub size_bytes: u64,
    /// True when the user sent it (SENT label or from an own address).
    pub is_sent: bool,
    pub has_body: bool,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub synced_at: DateTime<Utc>,
}

/// The paged list row: everything a list needs and nothing a body carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MessageSummary {
    pub id: MessageId,
    pub dig_id: DigId,
    pub thread_id: ThreadId,
    pub subject: String,
    pub from: Address,
    pub date: DateTime<Utc>,
    pub snippet: String,
    pub labels: Vec<String>,
    pub is_sent: bool,
    pub has_attachments: bool,
    pub disposition: Option<crate::classification::Disposition>,
    pub strata: Vec<String>,
    /// The open or snoozed Find this message belongs to, filled by the
    /// list reads from the index: a row that knows it can close its Find
    /// where it is read. Null once the Find is closed.
    pub find_id: Option<crate::ids::FindId>,
    /// True when `disposition` is a Shadow proposal (listed with
    /// `include_shadow`), not a decision that applied.
    #[serde(default)]
    pub shadow: bool,
    /// The user's review of the Shadow proposal, when they gave one.
    #[serde(default)]
    pub shadow_review: Option<ShadowReview>,
    /// Why an Unresolved message waits, in the decision's words; the
    /// Unresolved tray read it with one explain call per row (19 Oct 2026).
    #[serde(default)]
    #[ts(optional)]
    pub held_reason: Option<String>,
    /// A newer message of the same `+ Replaces` series (a store's next sale)
    /// made this one moot: it reads as read and sinks below its list.
    #[serde(default)]
    #[ts(optional)]
    pub superseded_by: Option<MessageId>,
    /// The level the message has: the user's own when they set one,
    /// otherwise the decision's.
    #[serde(default)]
    pub importance: crate::importance::Importance,
    /// True when `importance` is the user's own setting for this message.
    #[serde(default)]
    pub importance_set_by_you: bool,
}

/// What the user said about a Shadow proposal (`review_shadow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ShadowReview {
    Agreed,
    Disagreed,
}

impl ShadowReview {
    pub fn as_str(self) -> &'static str {
        match self {
            ShadowReview::Agreed => "agreed",
            ShadowReview::Disagreed => "disagreed",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "agreed" => Some(ShadowReview::Agreed),
            "disagreed" => Some(ShadowReview::Disagreed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Thread {
    pub id: ThreadId,
    pub dig_id: DigId,
    pub provider_id: String,
    pub subject: String,
    pub messages: Vec<Message>,
}

/// Whether a draft carries the account's signature. The Director and the
/// CLI never write the signature themselves; Rust inserts it at save time
/// when this says `Account` (`riddle_mail::compose::assemble_draft`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SignatureChoice {
    #[default]
    Account,
    None,
}

/// Where a draft attachment's bytes come from. A local path is accepted
/// from the user principal only; an agent attaches by reference to a
/// message it read ("forward the PDF from Janice's mail").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum DraftAttachmentSource {
    Local {
        path: String,
    },
    #[serde(rename_all = "camelCase")]
    Forwarded {
        message_id: MessageId,
        attachment_id: String,
    },
}

/// A file on its way out with a draft. `inline_cid` is set for an image
/// the body references as `cid:`; the sender turns it into a
/// `multipart/related` part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DraftAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub inline_cid: Option<String>,
    pub source: DraftAttachmentSource,
}

/// A draft as stored and as the composer edits it. Every field a client may
/// leave out defaults, so a draft the Director writes (`to`, `subject`,
/// `bodyText`) and a row stored before the composer grew rich text both
/// load. `body_text` is derived from `body_html` at save time unless the
/// draft is `plain_text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Draft {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub dig_id: DigId,
    pub provider_id: Option<String>,
    pub thread_id: Option<ThreadId>,
    pub in_reply_to: Option<MessageId>,
    #[serde(default)]
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    #[serde(default)]
    pub bcc: Vec<Address>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body_text: String,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
    /// The formatted body, sanitized to the composer's allowlist at save
    /// time; `None` for a plain-text draft. What is stored is what is sent.
    #[serde(default)]
    pub body_html: Option<String>,
    /// Send text only: no HTML part, no formatting.
    #[serde(default)]
    pub plain_text: bool,
    /// The sending address when it is not the account's primary: one of
    /// the Dig's aliases. `None` sends from the primary.
    #[serde(default)]
    pub from: Option<Address>,
    #[serde(default)]
    pub signature: SignatureChoice,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    /// Scheduled: the draft goes out at this time unless cancelled.
    #[serde(default)]
    pub send_at: Option<DateTime<Utc>>,
    /// The send is in progress (the undo-send delay or the scheduled time
    /// has passed and the provider call is under way).
    #[serde(default)]
    pub sending: bool,
}

/// What kind of label: Gmail's own (Inbox, Starred), a category tab, one
/// the user made, or one Riddle made (`Riddle/…`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LabelKind {
    System,
    Category,
    User,
    Riddle,
}

/// One label of one account, with its name and how much stored mail it
/// carries, for the Labels page and the Inbox filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LabelSummary {
    pub dig_id: DigId,
    /// The provider's id (`Label_28`, `INBOX`): what messages carry.
    pub id: String,
    /// The provider's name (`Receipts/2026`, `INBOX`); the id when the
    /// account's label list has not been fetched yet.
    pub name: String,
    pub kind: LabelKind,
    #[ts(type = "number")]
    pub messages: u64,
    #[ts(type = "number")]
    pub unread: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderLabel {
    pub id: String,
    pub name: String,
    /// True for labels Riddle created (carry the managed-by marker).
    pub managed_by_riddle: bool,
    pub system: bool,
}

/// A calendar invitation as the message page's invite card shows it,
/// parsed in Rust from the message's `text/calendar` part
/// (`riddle_mail::invite`, `docs/DAILY_DRIVER_PLAN.md` §10). Times are
/// UTC; `all_day` says the event was given as dates, so the card shows the
/// day and no hour. `my_status` is the account's own `PARTSTAT`
/// (`NEEDS-ACTION`, `ACCEPTED`, `TENTATIVE`, `DECLINED`) when the account
/// is among the attendees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Invite {
    /// `REQUEST`, `CANCEL`, `REPLY`, `PUBLISH`: the iTIP method, upper case.
    pub method: Option<String>,
    pub summary: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub all_day: bool,
    pub location: Option<String>,
    pub organizer: Option<Address>,
    pub attendees: Vec<Address>,
    pub my_status: Option<String>,
}
