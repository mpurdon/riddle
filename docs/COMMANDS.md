# IPC command surface

The contract between the React client and the Rust core. Reads are Tauri
commands; every mutation goes through one generic `invoke_action` command so
the Action layer (`ARCHITECTURE.md` §8) is the only path that changes state.
Types named here are the ts-rs bindings in `apps/desktop/src/bindings/`
unless marked *(spec)*, in which case the shape is given inline and the
frontend mirrors it in `src/lib/types.ts` until the binding exists.

All commands return `T` or throw `RiddleError {kind, message, detail}`.
Arguments are camelCase. Ids are strings.

## Mutations

| command | args | returns |
|---|---|---|
| `invoke_action` | `{ invocation: ActionInvocation }` | `ActionOutcome`; throws `needs_confirmation` with a `PendingAction` in `detail` |
| `list_actions` | – | `ActionMeta[]` |
| `list_pending` | – | `PendingAction[]` |

To confirm: re-invoke with `pendingId` set and the same `action`/`args`.

### Action names and args (all via `invoke_action`)

```
archive_messages        { digId, messageIds[] }
move_to_spoil           { digId, messageIds[] }
mark_contamination      { digId, messageIds[] }
restore_messages        { digId, messageIds[] }            (from Spoil/Contamination to Unresolved, records a correction)
resift                  { digId? }                         (user only; every message Riddle decided is sifted again with the current rules; your decisions are kept, earlier ones stay as history)
decide_again            { digId, messageIds[] }            (sends those messages back to Sift under the current rules; an open Find on one closes as Superseded and returns if it still is one; undo puts the earlier decision and the Find back)
apply_mesh_to_history   { meshId, windowDays? = 30 }       (TwoStep; the active Mesh's changed set from the window is sent back to Sift the same way; your decisions are kept; at most 2,000 messages; windowDays is clamped to 1–365 wherever it is read, including update_mesh's simulation)
set_disposition         { digId, messageId, disposition: Disposition, findType?, dueAt? }   (user correction; dueAt is RFC 3339 and in the future, put on the Find it opens or joins: "follow up by…"; a later call moves the date, undo puts it back)
mark_read               { digId, messageIds[] }            (silent; opening a message calls it after the dwell set in compose.markReadAfter; undo marks unread again)
mark_unread             { digId, messageIds[] }
star_messages           { digId, messageIds[], starred: bool }   (Gmail's star; undo puts each message back as it was)
move_to_trash           { digId, messageIds[] }            (Gmail's Trash: TRASH on, INBOX off, through the outbox; undo untrashes; agents need Trusted)
report_spam             { digId, messageIds[] }            (Contamination in Riddle, the same correction as mark_contamination, and Gmail's SPAM through the outbox; undo retracts both; agents need Trusted)
not_spam                { digId, messageIds[] }            (SPAM off, INBOX on, and the message decided again under the current rules even when you decided it; undo puts the label and the earlier decision back)
                                                            Every bulk message Action above, and archive_messages, move_to_spoil and mark_contamination, asks with a two-step confirmation that shows the count above 200 messages, whoever asks (riddle_actions::BULK_ASK_AT).
label_messages          { digId, messageIds[], strata: string[] }
snooze_messages         { digId, messageIds[], until }
resolve_find            { findId }
dismiss_find            { findId }
snooze_find             { findId, until }
retype_find             { findId, findType }
undo_activity           { activityId }
create_mesh             { text, scope?: MeshScope, status?: 'draft'|'shadow'|'active' }
update_mesh             { meshId, text, changeNote? }
set_mesh_status         { meshId, status }
delete_mesh             { meshId }        restore_mesh { meshId }
propose_signal          { signal: Signal (name, definition, primitive, choices) }
test_signal             { name, version?, definition?, sampleSize? }   → SignalTestReport (spec)
promote_signal          { name, version }
evaluate_signal         { digId, messageId, name, version }            → SignalEvaluation
rename_stratum          { stratumId, name }     merge_strata { fromId, intoId }   create_stratum { name, description }
create_draft            { digId, draft: Draft }   update_draft { digId, draft }   delete_draft { digId, draftId }
                                                  (the caller's words only: `to`, `cc`, `bcc`, `subject`, `bodyText`, optional `bodyHtml`, `threadId`, `inReplyTo`, `from` (an alias), `signature: 'account'|'none'`, `plainText`, `sendAt`;
                                                   on save Rust sanitizes `bodyHtml` to the composer allowlist, quotes the `inReplyTo` message under an attribution line, inserts the account's signature once, and derives `bodyText` from the HTML unless `plainText`;
                                                   a `from` that is not the account's primary or one of its aliases is refused as `invalid`)
add_draft_attachment    { digId, draftId, source: { kind: 'local', path } | { kind: 'forwarded', messageId, attachmentId }, inline?: bool, filename?, mimeType? }
                                                  (InPlaceUndo, Low, Act. A `local` path is accepted from you (the app, the CLI) only and refused as `invalid` for every agent before anything is stored or a pending row written; the Director attaches by `forwarded` reference to an attachment of a message in the store.
                                                   Local bytes are copied into `dataDir/drafts/<draftId>/<attachmentId>` at add time; a forwarded file is fetched through the received-attachment cache at send time, once. `inline` marks an image the body references as `cid:<inlineCid>`.
                                                   Refused as `invalid` with the reason the composer shows ("Attachments total 31 MB; Gmail's limit is 25 MB") when the draft would pass 25 MB. Result `{ draft, attachment }`; summary "Attached <name> (<size>)"; undo removes it)
remove_draft_attachment { digId, draftId, attachmentId }   (InPlaceUndo, Low, Act; a local file's bytes stay in the draft store until the draft is sent or deleted so undo can attach it again)
send_message            { digId, draftId, sendAt? }   (High; preview shows the real recipients, `sendAt` and the attachment count.
                                                   Now: no `sendAt`, and no undo-send delay (an agent, the CLI, or `settings.compose.undoSendSeconds` 0) → the send goes at once, TwoStep, not undoable: "Sent \"<subject>\"".
                                                   Scheduled: with `sendAt` (future RFC 3339), or for the user principal with the delay on → the draft is marked `sendAt`/`sending` and a durable `SendScheduled` job is queued due then; summary "Sending in 10 s" or "Scheduled for Tue 09:00"; result `{ scheduled: true, sendAt, draftId, jobId }`.
                                                   Tier: InPlaceUndo for the user with the delay on (the delay is the confirmation), TwoStep otherwise; the egress gate is unchanged (an agent that read untrusted content gets Approval with or without `sendAt`).
                                                   Undo while scheduled is `cancel_send`; after the job sent, undo fails `invalid` "already sent at 14:02". A draft already scheduled is refused: cancel it first)
cancel_send             { digId, draftId }        (InPlaceUndo, Low, Act; clears `sendAt`/`sending`, cancels the job, the draft reopens: "Cancelled the send; the draft is open again". Undo schedules it again for the same time, refused if it has passed)
start_expedition        { goal, scope: ExpeditionScope, budget: ExpeditionBudget }
cancel_expedition       { expeditionId }
add_never_hidden        { entry }                 remove_never_hidden { entry }
save_user_profile       { profile: UserProfile }
save_settings           { settings: Settings }    (applies to the running app at once)
set_secret              { secret: "jev_api_key" | "gmail_client_secret", value }   (user only; stored in the keychain, never recorded)
clear_secret            { secret }                (user only)
import_gmail_client     { text }                  (user only; Google's client JSON: id to settings, secret to the keychain)
install_detected_packs  {}                        (TwoStep; the packs every mailbox starts with ([detect] always: Core, Accounts), Active with their defaults; what the app runs itself when an account's first listing completes; undo takes them off)
dismiss_pack_offer      { packId }                (Not now on a Summary offer; the pack is not offered again; undo offers it)
add_fixture_dig         { name, email, seed?, count?, group?, privacy?, projection? }
connect_gmail           { name?, group?, privacy?, projection?, loginHint?, digId? }   (with digId: sign an existing Dig in again; it keeps its history and runs a catch-up)
review_shadow           { digId, messageId, agree: bool, disposition? }   (Agree counts for the Shadow Mesh and marks the row; Disagree records your decision as a correction)
dismiss_pending         { pendingId, reason? }              (decline a proposal; the pending action is removed and Activity records it)
remove_dig              { digId }
update_dig              { dig: Dig }
save_dig_group          { group: DigGroup }
arm_dev                 { armed: boolean }
refresh_now             { digId? }                         → { digId, heard }; one account or all; the app turns it into a sync job, then Sift and projection follow
cancel_job              { jobId }    pause_job { jobId }   resume_job { jobId }
inject_fixture_message  { digId, template?: string, from?, subject?, body? }   (Demo Mode)
apply_update_preview    { keep: boolean }
export_meshes           { includeDisabled? }   → { text, count }
import_meshes           { text }               (Drafts, or a new version when the name exists; undo removes them)
unsubscribe             { digId, messageId }   (List-Unsubscribe one-click; external; no undo)
permanent_delete        { digId, messageIds[] } (TypeCount; no undo)
```

## Reads

| command | args | returns |
|---|---|---|
| `summary` | `{ digId? }` | `Summary`; with `digId` the numbers cover that one Dig; `packOffers` are the rule packs the mail matches that are neither installed nor declined |
| `pack_offers` | `{ digId? }` | `PackOffer[]`: `{ packId, name, reasonInWords, matchedMessages }`, largest match first, from each pack's `[detect]` block over the sync window (`always` packs are installed at the first listing and never offered) |
| `task_centre` | – | `TaskCentre`; `judge` and `llm` carry each client's `ServiceHealth` (breaker, last success, last failure), `null` when not configured |
| `list_digs` | – | `Dig[]` |
| `list_dig_groups` | – | `DigGroup[]` |
| `list_messages` | `{ digId?, filter: MessageFilter (spec), page: PageRequest }` | `Page<MessageSummary>` (across Digs when `digId` absent) |
| `get_message` | `{ digId, messageId }` | `Message` (`bodyHtml` sanitized, remote content stripped) |
| `get_thread` | `{ digId, threadId }` | `Thread` |
| `explain` | `{ digId, messageId }` | `Explanation` |
| `fetch_attachment` | `{ digId, messageId, attachmentId }` | `FetchedAttachment`: `{ messageId, attachmentId, filename, mimeType, sizeBytes, path, cached }`; the bytes into the cache (Gmail on a miss), `attachmentId` is `AttachmentMeta.providerId`; `not_found` when the message is gone at Gmail |
| `inline_images` | `{ digId, messageId }` | `Record<contentId, dataUri>`: every `cid:` part as a `data:` URI (an HTML part as `text/plain`) |
| `parse_invite` | `{ digId, messageId }` | `Invite | null`: the message's calendar invitation for the invite card, `{ method?, summary?, startsAt?, endsAt?, allDay, location?, organizer?: Address, attendees: Address[], myStatus? }`, parsed in Rust (`riddle_mail::invite`) from the first `text/calendar` / `.ics` part (fetched through the attachment cache) or an inline `BEGIN:VCALENDAR` body, the same test as Sift's `has_calendar_part` fact, so the card shows exactly when the fact holds. Times are UTC (a `TZID` is converted when it is an IANA zone, read as UTC otherwise); `allDay` means `VALUE=DATE`; `myStatus` is the account's own `PARTSTAT` (`NEEDS-ACTION`, `ACCEPTED`, `TENTATIVE`, `DECLINED`) matched against its address and aliases. `null` when there is no calendar part; `invalid` when the part has no event. Open in Calendar is `fetch_attachment` + `open_attachment` on the same part |
| `open_attachment` / `quick_look` / `reveal_attachment` | `{ path }` | desktop only; `path` must be one `fetch_attachment` returned (under the attachment cache), else `invalid`. Quick Look is `qlmanage -p`, macOS only |
| `save_attachment` | `{ path, to }` | desktop only; copies the cached file to `to` (the save dialog's choice); returns `to` |
| `save_attachments` | `{ items: [{ path, filename }], dir }` | desktop only; Save all into `dir`, suffixing ` (2)` rather than replacing; returns the paths written |
| `attachment_preview` | `{ path, mimeType }` | desktop only; a cached raster image as a `data:` URI for the chip's thumbnail; `invalid` for other types or over 8 MB |
| `decide_preview` | `{ digId, messageId }` (or a `riddle://message/…` link as `messageId`) | `DecisionPreview`: today's rules run over the message through the non-persisting pipeline; the would-be classification and trace beside the stored ones, `changed`, and `diff` in one sentence. Nothing is written but any judge usage |
| `search` | `{ query, digId?, page, shadowOnly? }` | `Page<MessageSummary>`; `shadowOnly` lists Shadow proposals (`shadow`, `shadowReview` on each row) |
| `priority_inbox` | `{ digId?, page }` | `Page<MessageSummary>`: the Priority inbox. Messages carrying a chosen Stratum, a chosen provider label (`STARRED`, `IMPORTANT`) or belonging to an open Find at or above the chosen priority, OR-combined; the criteria are `settings.priorityInbox`, read by the backend, so no filter is sent |
| `list_finds` | `{ status?, findType?, digId?, page }` | `Page<Find>` |
| `get_find` | `{ findId }` | `Find` |
| `list_activity` | `{ digId?, actor?, action?, since?, until?, page }` | `Page<Activity>` |
| `get_activity` | `{ activityId }` | `Activity` |
| `list_meshes` | `{ includeDeleted? }` | `Mesh[]` (latest version each) |
| `get_mesh` | `{ meshId, version? }` | `Mesh` |
| `mesh_versions` | `{ meshId }` | `Mesh[]` |
| `parse_mesh` | `{ text }` | `Mesh` (unsaved; throws `invalid` with line info in detail) |
| `simulate_mesh` | `{ text?, meshId?, version?, windowDays? = 90 }` | `SimulationReport` (windowDays clamped to 1–365) |
| `list_signals` | – | `Signal[]` |
| `compare_signal_versions` | `{ name, versionA, versionB }` | `{ compared, agree, disagree, agreement, samples[] }` |
| `signal_versions` | `{ name }` | `Signal[]` |
| `signal_evaluations` | `{ digId, messageId }` | `SignalEvaluation[]` |
| `list_strata` | – | `Stratum[]` |
| `list_conversations` | – | `Conversation[]` (no turns) |
| `get_conversation` | `{ conversationId }` | `Conversation` |
| `director_send` | `{ conversationId?, message, digIds? }` | `{ conversationId }` then `DirectorDelta`/`DirectorToolCall`/`DirectorDone` events |
| `director_retry` | `{ conversationId }` | `{ conversationId }`; drops the failed Director turns at the end and runs your last message again. A failed turn carries `failure { kind, retryAfterSecs? }`; the client counts down and retries by itself when the provider named a wait |
| `list_expeditions` | – | `Expedition[]` |
| `get_expedition` | `{ expeditionId }` | `Expedition` |
| `list_drafts` | `{ digId?, includeScheduled? = false }` | `Draft[]`, newest first; every enabled account when `digId` is absent; scheduled drafts (the Outbox) left out unless `includeScheduled` |
| `get_draft` | `{ digId, draftId }` | `Draft` |
| `list_scheduled` | – | `Draft[]` with `sendAt` set (and `sending` true), across accounts, soonest first (the Outbox) |
| `suggest_recipients` | `{ q, digId?, limit? = 8 }` | `Recipient[]`: `{ email, name?, gloss, warning? }`, ranked by `riddle_people::rank_recipients` (people you have written to first, then relationship strength, messages to them, last contact; automated senders and lists sink but stay; the account's own address and aliases are left out); `warning` names authentication failures or spam verdicts |
| `get_settings` | – | `Settings` (spec) |
| `get_user_profile` | – | `UserProfile` |
| `privacy_statement` | `{ digId? }` | `string` |
| `read_trace` | `{ digId, traceId }` | `DecisionTrace` |
| `recent_traces` | `{ digId?, limit? }` | `DecisionTrace[]` |
| `usage_summary` | `{ sinceDays? }` | `UsageSummary` |
| `trust_stats` | `{ digId?, sinceDays? }` | `TrustStats`: decisions, corrections, undos, what would have been archived, per-rule precision, and one offer when an account's last Spoil calls all stood |
| `trace_stats` | `{ digId?, sinceDays? }` | `TraceStats` (spec) |
| `dev_info` | – | `DevInfo` (spec, exists); `swallowed` is the swallowed-failure table: `{ category, site, count, lastAt, lastError }[]` |
| `dev_armed` | – | `boolean` |
| `probe_judge` / `probe_llm` / `probe_provider {digId}` | | `{ ok, latencyMs, message, health? }`; the judge and LLM probes add the client's `ServiceHealth` after the call. `probe_judge` adds `notSetUp: true` when there is no key where the settings look (the keychain, production's default) or no provider: a setup to finish, apart from a failure |
| `read_app_logs` | `{ limit?, category?, level?, text? }` | `LogLine[]` |
| `log_categories` | – | `string[]` |
| `in_flight_calls` | – | `{ command, elapsedMs }[]` |
| `export_diagnostics` | – | the redacted diagnostics bundle, a JSON object: `{ exportedAt, redaction, runtime: DevInfo, taskCentre, traceStats, judge: { identity, health }, llm, digs: [{ id, name, provider, privacy, projection, disabled, status }], actions, settings (OAuth client as present-or-absent), swallowed, warnings }` |
| `update_preview` | – | `UpdatePreview | null` (spec) |
| `test_notification` | – | `{ sent }`; desktop only, shows a system notification |
| `list_shortcuts` | – | not a command; the table lives in the UI |

### Director read tools

The Director's fixed read-tool list (`riddle_agent::tools::ReadTool`): `list_messages`, `get_message`, `get_thread`, `search`, `list_finds`, `list_meshes`, `list_signals`, `explain_decision`, `preview_decision`, `list_activity`, `simulate_mesh`, `mesh_corrections`, and the composer's four: `find_people { q, digId?, limit? }` (over `suggest_recipients`; names and addresses only, so it does not flip the untrusted flag), `list_drafts { digId? }`, `get_draft { digId, draftId }` and `list_scheduled {}` (draft bodies are the user's words: untrusted, redacted in the record, `bodyHtml` never returned). The Director writes only `bodyText` (and `bodyHtml` when formatting is asked for); the quote, the attribution line and the signature are Rust's.

### CLI verbs over the same Actions

`riddle` (crates/riddle-cli) is the test harness for the Director tools as
much as a surface of its own (`docs/DAILY_DRIVER_PLAN.md` §11): every verb
below calls the Action named in brackets as `Principal::Cli`, prints the
Activity sentence on stderr and the outcome JSON (`result`, `activityId`,
`summary`) on stdout, and exits non-zero with the error's message and kind
(`invalid` 2, `policy_denied` 3, `not_found` 4). A `TwoStep` or `TypeCount`
tier prints the preview and asks `Proceed? [y/N]` on stdin unless `--yes`
(`--progress` implies it). `--offline` boots without a keychain or a model.
Messages are named by id with `--dig <id>`, or by a `riddle://message/…`
link copied from the message page, which carries the Dig; one account per
run. A draft is found by id across every enabled account unless `--dig`
names one.

```
riddle mail read|unread <ids…> [--dig <id>]              (mark_read / mark_unread)
riddle mail star|unstar <ids…> [--dig <id>]              (star_messages, starred true/false)
riddle mail trash <ids…> [--dig <id>]                    (move_to_trash)
riddle mail spam|notspam <ids…> [--dig <id>]             (report_spam / not_spam)
riddle draft new --to <addr>… [--cc <addr>…] [--bcc <addr>…] [--subject …]
                 (--body … | --body-file <path>) [--from <alias>] [--plain] [--dig <id>]
                                                         (create_draft; --dig is optional when one account is connected;
                                                          an address is `Name <a@b>` or `a@b`; Rust adds the signature)
riddle draft reply <messageId | link> [--dig <id>] (--body … | --body-file <path>) [--plain]
                                                         (create_draft with threadId and inReplyTo set, to the Reply-To or the
                                                          sender, "Re: " once; the original is quoted under an attribution line)
riddle draft attach <draftId> <path> [--inline] [--dig <id>]   (add_draft_attachment, source local; the path is made absolute)
riddle draft send <draftId> [--at <rfc3339>] [--dig <id>]      (send_message; --at schedules it: the draft moves to the Outbox)
riddle draft list [--dig <id>]                           (list_drafts, open drafts newest first; one line each on stderr)
riddle outbox list                                       (list_scheduled: scheduled drafts with their send times)
riddle outbox cancel <draftId> [--dig <id>]              (cancel_send; the draft reopens)
```

### MCP tools (`riddle mcp [--allow-mutations]`)

The read tools always on offer include the composer's four, served as the
Director gets them: `find_people { q, digId?, limit? }` (over
`suggest_recipients`), `list_drafts { digId? }`, `get_draft { digId,
draftId }` and `list_scheduled {}`, draft bodies as text (`bodyHtml` is
removed). With `--allow-mutations` every non-user-only Action is a tool
named `action.<name>` with `{ args, digId? }`, `args` carrying the
Director's schema (`docs/COMMANDS.md` names above, the draft's shape for
`create_draft` / `update_draft`): `action.mark_read`, `action.mark_unread`,
`action.star_messages`, `action.move_to_trash`, `action.report_spam`,
`action.not_spam`, `action.create_draft`, `action.update_draft`,
`action.delete_draft`, `action.add_draft_attachment` (by `forwarded`
reference only: a `local` path from `Principal::Mcp` is refused `invalid`
before any pending row), `action.remove_draft_attachment`,
`action.send_message`, `action.cancel_send`. Every mutation from an
external agent comes back `{ pending: PendingAction, pendingId, message }`
and runs only when `confirm_action { pendingId }` approves it; the Action
layer's own rules apply on top (bulk asks with the count above 200, Trash
and spam need Trusted, the egress gate on a send).

### Spec-only shapes

```ts
interface MessageFilter {
  disposition?: 'find'|'filed'|'spoil'|'contamination'|'unresolved'
  findType?: FindType; label?: string; query?: string; from?: string
  threadId?: string; since?: string; until?: string; stratum?: string
  unclassifiedOnly?: boolean
}
interface Settings {
  schemaVersion: number
  uiLevel: 'essentials'|'everything'|'developer'  // how much the app shows; the one switch
  developerMode: boolean  // derived: true exactly when uiLevel is 'developer'
  logLevel: 'error'|'warn'|'info'|'debug'|'trace'
  notifyPriorityThreshold: number; shadowPeriodDays: number
  priorityInbox: { strata: string[]; labels: string[]; minFindPriority: number | null; findTypes: FindType[] }
  judge: { provider: 'jev'|'null'|'scripted'; model: string; keySource: 'env'|'keychain'|'ssm'; ssmProfile?: string; ssmParameter?: string; apiKeyPresent: boolean }
  llm: { provider: 'bedrock'|'null'|'scripted'; profile: string; region: string; escalationModel: string; directorModel: string }  // default us.anthropic.claude-sonnet-4-5-20250929-v1:0 (Sonnet 5 is not enabled on the account)
  budgets: { dailyJudgeUsd: number; dailyLlmUsd: number; escalationPerDigUsd: number }
  gmail: { clientId: string; clientSecretPresent: boolean }
  autonomy: { default: Autonomy; perDig: Record<string, Autonomy>; perAction: Record<string, Autonomy> }
  projectionDefault: ProjectionMode; privacyDefault: PrivacyMode
  launchAtLogin: boolean; closeToHide: boolean
}
interface SignalTestReport { name; version; sampleSize; agreement; falsePositives; falseNegatives; uncertain; latencyMs; costUsd; distribution: Record<string, number>; samples: { messageId; digId; expected?; got; confidence }[] }
interface TraceStats { count; escalated; unresolved; avgTotalMs; avgJudgeMs; judgeTokens; judgeCostUsd; llmCostUsd }
interface UpdatePreview { fromVersion; toVersion; changedSignals: number; changedMeshes: number; report: SimulationReport }
interface DevInfo { build: BuildStamp; dev; os; arch; uptimeSeconds; dataDir; logDir; configDir; cacheDir; stores: {label; path; sizeBytes}[]; storeFault: string|null; logLevel }
```

## Jobs the composer queues

`JobKind::SendScheduled` (`send_scheduled`, Interactive, Provider class), payload `{ digId, draftId }`, `dueAt` = the draft's `sendAt`; the queue holds a job until it is due (`Job.dueAt` is new on every job, `null` for the rest) and the Task Centre lists it as "Scheduled send". The handler does what `send_message` does now: mirrors the draft to the provider when dirty, sends the provider draft (raw when the provider lost it; the resumable upload with progress above 5 MB of attachments on Gmail), removes the draft row and its files, caches the sent copy, emits `MessagesChanged`, queues the follow-up sync, and records Activity under **you** (`action: send_message`, provenance note "Scheduled for … by Activity <id>"). A job due before this launch (Riddle was closed) records "Sent 1 message that was waiting while Riddle was closed" with the subject in `why`. A send that cannot go (no recipients, a file gone) reopens the draft, records a failed Activity, and the job fails; a provider that is away retries with the runner's backoff. The draft is gone or no longer scheduled → the job completes with nothing to do.

The provider draft mirror (`drafts.update`) is throttled: `create_draft` pushes at once; `update_draft`, `add_draft_attachment` and `remove_draft_attachment` push at most every 30 s and otherwise mark the draft dirty; a send pushes first when the draft is dirty. Draft directories with no draft row are swept at boot.

## Events

One Tauri event, `riddle://event`, carrying a `RiddleEvent`. The client
refetches on signals; it never expects data volume in an event.

## Settings additions

`settings.notifications` (`NotificationSettings`): `mode` is `brief` (default) or
`stream`; `briefTimes` up to four local `HH:MM`; `immediateTypes` the Find
types that may interrupt at once when due within `dueWithinHours`;
`neverHiddenImmediate`. In brief mode everything else is said in a brief at
the chosen times. Notifications carry the Find's type and reason, never its
subject. The dock badge counts open Finds plus Unresolved.

`settings.priorityInbox` (`PriorityInboxSettings`): what the `priority_inbox`
read surfaces, OR-combined. `strata` are Stratum names; `labels` are provider
label ids verbatim (default `["STARRED"]`); `minFindPriority` (default 70) is
the floor for an open Find's priority; `null` or `0` means any open Find (TOML
has no null, so it is written and read back as `0`); `findTypes` limits which Find types count, empty
meaning every type. Saved with the rest of the settings through
`save_settings`; the Priority page saves on every change.

`settings.judge` production defaults: `keySource = "keychain"` with no key
and no SSM profile or parameter (the dev profile takes SSM from `RIDDLE_DEV_AWS_PROFILE` and `RIDDLE_DEV_JEV_SSM_PARAMETER`). Until a
key is pasted (`set_secret { secret: "jev_api_key" }`, which also sets
`keySource` to `keychain` so the key pasted is the key used) Riddle sorts by
rules and hides nothing: the account status reads "Sorting by rules until
you add a judge key; nothing hidden", a message held for want of a judge
reads "Waiting for a judge key; …", and `probe_judge` says `notSetUp`.

`settings.gmail`: `clientId` (your own client), `useBuiltinClient` (default
true: sign in through the client baked into the build while no own id is
set; "Use your own" turns it off), and `builtinClientAvailable`, derived at
read time from the build (`RIDDLE_GOOGLE_CLIENT_ID`), never written. See
`docs/GMAIL_SETUP.md`.

`settings.effectivePrivacyDefault`: derived at read time, never written.
The privacy a new account and the sample mailbox start in: `privacyDefault`
once a judge key is present, `local_only` until then. The wizard's sentence
and the Summary's privacy line read it.

`settings.installPacksOnFirstSync` (default true): when an account's first
listing completes, the packs every mailbox starts with (`[detect] always`:
Core, Accounts) are installed Active, recorded in Activity under System.
Test boots turn it off.

`settings.sync` (`SyncSettings`, DAILY_DRIVER_PLAN §9): `activeCadence` is
`10s` (default), `1m` or `manual`, how often mail is checked while there is
system input; the other tiers follow from it (away 1 min, idle 5 min, quiet
hours 15 min, one tier slower on battery below 20 %) and are not settings.
`manual` polls nothing on its own; window focus, `refresh_now`, a send and an
outbox drain still sync. `quietHours` is `{ enabled (default true), from,
to }` with local `HH:MM` (default `23:00` to `07:00`; `to` before `from`
crosses midnight); the window slows polling only while there is no input.
`TaskCentre.polling` (`PollingStatus { state, everySeconds, heardAt }`)
reports the state the loop is in (`active`, `away`, `idle`, `quiet_hours`,
`manual`), the seconds between polls (`null` for none) and when a sync last
got an answer from the provider.

`settings.compose` (`ComposeSettings`): `markReadAfter` is `never`,
`at_once`, `1s` (default) or `3s`, when an opened message is marked read;
`undoSendSeconds` is `0`, `5`, `10` (default), `20` or `30`, the undo-send
window (its send path lands with M4).

## Mesh header additions

`Autonomy: Observe | Suggest | Act` caps what one Mesh's decisions may do in
the mailbox regardless of the account's rung; `Trusted` is refused (an
account setting). An update without the line keeps the previous version's
cap. `Mesh.autonomy` carries it in the binding.

## Typed fields added on 26 September (replacing client-side guesswork)

- `MessageSummary.shadow` / `MessageSummary.shadowReview` (`'agreed' | 'disagreed' | null`):
  with `MessageFilter.shadowOnly: true` the list holds only messages with a
  Shadow proposal, shown as the proposal, each with the user's review.
- `Dig.mailbox` (`MailboxEffect { writes: nothing | labels | labels_and_archive, held: autonomy | dev_unarmed | null }`):
  what Sift does to that mailbox right now, from the projection gate itself.
- `DigGroup.usedBy`: the Meshes and Strata that name the group; while any
  exist, rename and delete are refused.
- `ActionOutcome.summary` / `ActionOutcome.affected`: the Activity sentence
  and the entities the Action touched, for the toast and for refreshing by
  entity kind.
- `Mesh.demoted` (`{ at, reversed, decided }`): set when reversals sent the
  version back to Shadow; cleared by a status the user chooses.
- `RulePrecision.reversedOften`: the demotion rule's verdict.

## Rules in words (`riddle_mesh::humanize`, ARCHITECTURE.md §97)

- `Route.words` / `Guard.words`: the rule as a sentence, written by the
  parser (`parse_mesh`, `create_mesh`, `update_mesh`) and backfilled on every
  Mesh read: "When payment related is very likely and requires action is
  likely, it is something to pay under Finance."
- A Mesh decision's `reason` is the matched route read against that message,
  with its actual scores: "It appears payment related is almost certain and
  requires action is likely, so it is something to pay under Finance." Lists
  and detail headers show it; the Why card shows `matchedRule`, the grammar,
  and the route walk with each clause's actual value. Decisions stored
  before this are rewritten in words once per Dig at boot, from their
  stored trace, with no judge call.
