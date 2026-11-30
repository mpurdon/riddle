# Riddle as the daily driver: design and plan

*Written as a design on 2 November 2026 and built that night. The
"Status" section says what exists, where the build departed from the text
below, and what is left. The rest of the document is the design as
reviewed; section numbers are referenced from the code and the tests.*

## Status (3 November 2026)

Every stage of section 15 is built, with its Director tools and tests:
`cargo clippy --workspace --all-targets -- -D warnings`, the whole Rust
test suite, and the desktop `pnpm lint`, `pnpm test` (426 tests) and
`tsc` all pass. Nothing is committed yet.

| stage | built | notes |
|---|---|---|
| M1 Fast actions | `mark_read`, `mark_unread`, `star_messages`, `move_to_trash`, `report_spam`, `not_spam`; unread bold and the star in every list; mark read on open with the dwell setting; keys `a`, `⇧I`, `⇧U`, `⇧S`, `⌫`; adaptive polling with the Task Centre line; Director schemas | bulk over 200 asks for every principal (`riddle_actions::bulk_confirmation`), also for archive, Spoil and Contamination |
| M2 Files in | `fetch_attachment` with the disk cache and `attachment_cache` table, eviction in maintenance, chips with Open / Quick Look / Save / Save all, the Spoil and Contamination confirmation, inline images | inline images travel as `data:` URIs from the `inline_images` read, not a custom URI scheme (the sandboxed `srcdoc` frame already allows them) |
| M3 Writing | TipTap composer, quoting and signatures assembled in Rust on save (`riddle_mail::compose::assemble_draft`), plain-text toggle, recipient chips over `suggest_recipients`, From with aliases learned from sent mail, signature per account; Director read tools `find_people`, `list_drafts`, `get_draft`, `list_scheduled`; the send card, Apply all, Undo this turn | pop-out is a full-window route, not a second Tauri window |
| M4 Files out and sending | `add_draft_attachment` / `remove_draft_attachment` (agents by reference only), `multipart/mixed` and `related`, resumable upload over 5 MB, the 30 s draft mirror, `send_message` with the undo-send delay and `sendAt`, `cancel_send`, the `SendScheduled` job that survives a restart, the Outbox place | pasted images are not yet attached (no shell command to write the pasted bytes); "Insert image inline…" from a file is |
| M5 Mac polish | `scripts/daily-build.sh` (signed `Riddle.app`, `--install`), native `UNUserNotificationCenter` notifications with click-to-open in the bundled build (`osascript` fallback under `tauri dev`), `⌘O` own window, `⌘P` print, the invite card with Open in Calendar, CLI verbs `riddle mail|draft|outbox`, MCP reads and mail Actions | invite replies (Accept / Decline) not built, per decision 6 |

Decisions in section 16 were taken as recommended: `s` stays snooze and
`⇧S` is star; a send due while Riddle was closed goes on the next launch;
one signature per account; aliases from sent mail only; "always load
images" per sender not built; invites open in Calendar only; `⌫` is Trash;
TipTap; undo send 10 s; quiet hours 23:00 to 07:00 at 15 minutes; trash
and spam need Trusted from an agent; 200 is the bulk threshold; declining
a Director-written send card deletes its draft.

Two bugs outside the plan were found by its tests and fixed:
`Stores::dig` opened two stores for one Dig when two callers raced (the
sync's pages went into the one nobody kept), and `riddle_people::cadence_of`
read six consecutive days as Irregular because a one-day gap had no arm.

Still open: the people store does not know the user's Contamination marks,
so the recipient warning covers failed authentication only; the Gmail
resumable upload has no mocked-HTTP test; the invite's attribution date in
a quote is formatted in UTC.

Riddle already does the part no other client does: it decides what deserves
attention, explains itself, and takes corrections. What it lacks, measured
against Mimestream, is the ordinary work of an email client: writing mail
with formatting and files, handling the files that arrive, and the quick
per-message actions you do a hundred times a day without thinking.

This document goes feature by feature. Each one says what the user sees,
how it fits the existing seams (Actions, the outbox, confirmation tiers,
undo, the shortcut table), what changes in the data model, how it is
tested without the network, and what is still your call. The last sections
give the order of work, the decisions I need from you, and the risks.

## 0. Corrections to the first survey

A closer read changed four things from my first pass in chat:

- **Compose, reply and forward already have keys** (`c`, `r`, `f`) in the
  one shortcut table (`apps/desktop/src/lib/shortcuts.ts`), as do archive
  (`e`), Spoil (`#`) and snooze (`s`). The shortcut gap is smaller than I
  said: it is reply-all, read/unread, star, trash and attachments.
- **Opening a message does not mark it read**, and **the list does not show
  unread state.** `MessageList.tsx` bolds Finds, not unread mail; nothing in
  the client clears `UNREAD` on one message. `mark_place_read` (whole
  place) is the only read-state Action. For daily use this is the first
  thing you would notice, ahead of anything in the composer.
- **Inline images do not render.** The sanitizer keeps `cid:` references
  "for the custom protocol that serves inline attachments"
  (`riddle-mail/src/sanitize.rs`), but no protocol is registered in
  `src-tauri`. Signatures with logos and screenshots pasted into a mail
  show as broken images.
- **A signed daily build does not need CI.** `scripts/run-signed.sh` signs
  the dev binary with a local identity, and `pnpm tauri build --debug
  --bundles app` writes a double-clickable `Riddle.app`. The release
  workflow waits on secrets, but that is for distribution, not for you.

Everything else stands: plain-text-only composer, no attachments either
way, no autocomplete, no aliases, no undo send, no star/trash/spam
Actions, a 45-second poll.

## 1. The bar

"Daily driver" means: Mimestream can be quit for a week and nothing is
missed, nothing is harder, and nothing needs Gmail in a browser. Concretely,
over one working week:

1. While you are at the Mac, every mail that arrives is seen within
   15 seconds of Gmail having it. When you are not (idle, display off,
   asleep, overnight) Riddle slows down; what arrived is there, decided,
   when you come back.
2. Every reply you want to write can be written in Riddle: formatted,
   with files, to people you pick from a list, from the right address.
3. Every attachment that arrives can be opened, looked at and saved.
4. Read, unread, star, archive, trash, spam, label, snooze: one key each,
   undoable, reflected in Gmail within seconds.
5. The app runs from the Dock, notifies, and survives a Mac restart.

6. Anything you can do with a key, you can ask the Director to do in a
   sentence, and it happens through the same Actions, with the same
   confirmations, Activity rows and undo (section 11).

Section 15 orders the work so that the bar is reached in stages, and says
after which stage Mimestream can go.

## 2. Principles that constrain the design

These come from `CLAUDE.md`, `ARCHITECTURE.md` and `APPLICATION_FEATURES.md`
and are applied throughout rather than repeated per feature.

- **Actions are the capability boundary** (§8). Every new mutation is an
  Action with `ActionMeta`: tier, risk, reversibility, `projected` or
  `external`, autonomy floor. The Director, the CLI and MCP get them
  through the registry; section 11 says what each still needs (an
  argument schema, redaction keys, a read tool or two) so "for free" is
  earned rather than assumed.
- **Mailbox writes go through the outbox** (§15). Star, read, trash and
  spam are label changes to Gmail; they are enqueued with
  `riddle_projection::outbox::enqueue` as `mark_place_read` does
  (`riddle-app/src/places.rs:390`), so the dev build's Hold / Ask / Allow
  gate and the per-Dig projection mode apply unchanged. The store is
  updated at once; Gmail follows.
- **Confirmation tiers** (§51): `None`, `InPlaceUndo`, `TwoStep`,
  `TypeCount`, `PressHold`, `Approval`. A fast daily action is
  `InPlaceUndo` with a toast; anything that leaves the machine is `TwoStep`
  or has an undo window.
- **Undo is architectural** (§50). Every reversible Action returns restore
  data and implements `undo`. The toast's Undo and the `u` key already work
  off this.
- **Logs carry identifiers only.** Attachment filenames, recipient
  addresses and body text are content. Logs name message ids, attachment
  ids, byte counts and timings.
- **Deterministic presentation.** No model call formats anything here.
- **Tests never touch the network.** The fixture provider grows
  attachments, aliases and send-with-attachments so every path is tested
  in memory. Live tests are `#[ignore]` with the claim they prove.
- **Security threat model** (§58): mail is untrusted content. Attachments
  from Spoil or Contamination are opened only after a confirmation that
  names the disposition; HTML pasted into the composer is sanitized with
  the same `ammonia` allowlist before it is stored or sent.
- **House conventions**: disabled controls carry their reason; empty states
  say what to do; every shortcut exists in the one table or not at all.

## 3. Read state, star, trash, spam, reply-all (the fast actions)

### What you see

- Unread rows are bold in every list; the sender column is bold, the
  subject regular, as Mimestream does. Read rows are regular. (Finds keep
  their marker; the bold no longer means "Find".)
- Opening a message marks it read after a short dwell (default 1 s; a
  setting offers at once, 1 s, 3 s, never). The preview pane and the
  message page both count as opening. Marking read is silent: no toast.
- `shift+i` marks the selection read, `shift+u` unread. A toast with Undo.
- `shift+s` stars or unstars the selection. The star shows in the row
  where the attachment clip shows, and the Priority inbox picks it up
  because it already reads `STARRED`.
- `backspace` (and `delete`) moves the selection to Gmail's Trash. Toast
  with Undo for 30 days of Gmail's own retention; undo untrashes.
- Spam is deliberate, not a reflex, so **Report spam** is a menu item and
  a palette command, not a key. It marks the message
  Contamination in Riddle (a correction, as today) *and* adds Gmail's
  `SPAM` label through the outbox, so Gmail learns too. The reverse,
  **Not spam**, exists on Contamination rows that carry `SPAM`.
- `a` replies to all. `r` stays reply.

### Backend

New Actions in `riddle-app/src/places.rs` beside `mark_place_read`, sharing
its `set_unread` helper, generalised to a `set_labels` helper that takes
add/remove label ids and the outbox reason:

| action | args | tier | risk | undo | projected |
|---|---|---|---|---|---|
| `mark_read` | `{digId, messageIds[]}` | None (silent on open), InPlaceUndo from a key | Low | marks unread again | yes |
| `mark_unread` | `{digId, messageIds[]}` | InPlaceUndo | Low | marks read again | yes |
| `star_messages` | `{digId, messageIds[], starred: bool}` | InPlaceUndo | Low | restores the previous state per message | yes |
| `move_to_trash` | `{digId, messageIds[]}` | InPlaceUndo | Medium | `untrash` (Gmail keeps trash 30 days; undo after that fails with a clear reason) | yes |
| `report_spam` | `{digId, messageIds[]}` | InPlaceUndo | Medium | removes `SPAM`, restores the earlier disposition | yes |
| `not_spam` | `{digId, messageIds[]}` | InPlaceUndo | Low | re-adds `SPAM` | yes |

Notes:

- `move_to_trash` is distinct from `permanent_delete` (TypeCount, no undo)
  and from `move_to_spoil` (Riddle's own place, hides nothing in Gmail).
  The Spoil page keeps its meaning; trash is for mail you want gone from
  Gmail too. The Why card on a trashed message still explains the earlier
  decision.
- Trash and spam need `MailProvider` methods that exist (`trash`) or map to
  `modify_labels` (`SPAM`, `TRASH` are labels in Gmail; the provider's
  `trash` already calls the dedicated endpoint, which is cheaper, 5 units).
  Untrash needs `users.messages.untrash`: one new client method and one
  trait method with a default that removes the `TRASH` label.
- The sync engine already treats a provider-side `SPAM` change as a return
  to Sift. Riddle writing `SPAM` itself must be attributed as Riddle's own
  echo (the outbox reconciliation does this for every projected write), so
  it does not count as a second correction.
- Dwell-to-read lives in the client (a timer in the message view calling
  `mark_read` with `successToast: false`); the Action is the same one the
  key uses. A message you open from Spoil or Contamination is *not* marked
  read automatically: reading what Riddle hid is review, not reading.

### Shortcut table additions (`messages` scope)

```
{ id: 'reply_all',   keys: 'a',         label: 'Reply to all' }
{ id: 'mark_read',   keys: 'shift+i',   label: 'Mark as read' }
{ id: 'mark_unread', keys: 'shift+u',   label: 'Mark as unread' }
{ id: 'star',        keys: 'shift+s',   label: 'Star or unstar' }
{ id: 'trash',       keys: 'backspace', also: 'delete', label: 'Move to Gmail's Trash' }
```

`shift+s` rather than Gmail's `s` because `s` is snooze everywhere in
Riddle already (Finds and messages) and changing it would move a key you
have learned. Decision 1 below asks whether you would rather have Gmail's
layout (`s` star, `b` snooze).

### Tests

Sentence-style, in `riddle-app`: `opening_a_message_marks_it_read_after_the_dwell_and_not_from_spoil`,
`trash_then_undo_puts_the_message_back_in_the_inbox_with_its_labels`,
`report_spam_records_one_correction_and_one_outbox_write`,
`riddles_own_spam_write_echoing_back_is_not_a_correction`. Frontend:
the list renders unread bold from `labels` containing `UNREAD`, and the
dwell timer is cancelled when the selection moves before it fires.

### Size

Small. Two to three sessions including the list styling and tests.

## 4. Received attachments: open, preview, save, inline images

### What you see

- Attachment chips become buttons. Click opens with the default app; a
  hover reveals **Quick Look** (space bar when a chip is focused), **Save…**
  and **Save all…**. Image and PDF attachments show a thumbnail on the
  message page.
- The first time an attachment is opened, the chip shows a progress ring
  while the bytes come from Gmail; afterwards it opens at once from the
  cache.
- Inline images (`cid:` parts) render in place in the message body.
- From Spoil or Contamination, opening an attachment first asks: "Riddle
  decided this message is Contamination (phishing). Open *invoice.pdf*
  anyway?" The confirmation names the disposition and the reason from the
  decision. Save does not ask; Quick Look does not ask (it does not run the
  file).

### Backend

- `MailProvider::get_attachment(message_provider_id, attachment_id) ->
  Result<Vec<u8>>`. Gmail: `users.messages.attachments.get`, decoded from
  base64url, quota cost 5 (add `cost::ATTACHMENT_GET`). Fixture: bytes
  from the fixture tree.
- A new read service, not an Action (reading is not a mutation):
  `fetch_attachment { digId, messageId, attachmentId } -> { path, mimeType,
  sizeBytes, cached: bool }`. It writes to
  `cacheDir/attachments/<digId>/<messageId>/<attachmentId>/<safe filename>`
  and returns the path. The filename is sanitised (no path separators, no
  leading dot, length-capped; the original name kept beside it in an
  index row for display). Cache rows live in a new `attachment_cache`
  table in the Dig store: `(message_id, attachment_id, path, size, fetched_at,
  last_opened_at)`. Maintenance (the existing six-hourly job) evicts to a
  size cap (default 2 GB) by last opened.
- **Opening** uses the opener plugin (`opener:allow-open-path`, a new
  capability). **Quick Look** shells `qlmanage -p <path>` from a thin Tauri
  command (macOS only; the button is absent elsewhere). **Save** uses the
  dialog plugin's save and copies from the cache. None of these are
  Actions: they change nothing in Riddle or Gmail. Activity does not record
  opens (that would be a log of what you read).
- **Inline images**: register a `riddle-cid` URI scheme in `src-tauri`
  (`register_uri_scheme_protocol`) that answers
  `riddle-cid://<digId>/<messageId>/<contentId>` from the cache, fetching
  on a miss. The sanitizer's kept `cid:` references are rewritten to this
  scheme at display time in `MessageBody.tsx`. The webview's `srcdoc`
  iframe keeps its sandbox; the scheme serves bytes with the part's MIME
  type and `Content-Disposition: inline`, never HTML (an HTML inline part
  is served as `text/plain`).
- Remote images: unchanged (blocked, "Load remote images (N)"). A
  per-sender **Always load images from this sender** option is added to the
  same control, stored in the index store's kv under
  `images.allow:<registrable domain>`, never offered on Spoil or
  Contamination. Decision 5 asks whether you want it at all.

### Edge cases

- An attachment larger than 100 MB: fetched in one request still (Gmail
  returns it whole); show a size warning before fetching over 25 MB on a
  metered connection? No: keep it simple, fetch, show progress.
- A message whose provider copy is gone (deleted in Gmail): the fetch
  returns `NotFound`; the chip says "No longer in Gmail".
- `text/calendar` parts are attachments today (`invite.ics`); section 10
  gives them a card instead.

### Tests

`fetching_an_attachment_caches_it_and_the_second_open_reads_no_provider`,
`an_attachment_filename_with_path_separators_is_written_under_a_safe_name`,
`an_inline_part_is_served_with_its_mime_type_and_an_html_part_as_text`,
`opening_an_attachment_from_contamination_needs_a_confirmation_that_names_the_reason`.
Cache eviction by size and last-opened.

### Size

Medium. Three to four sessions; the custom scheme and the Spoil
confirmation are the parts most likely to take longer than expected.

## 5. The composer: rich text, quoting, signatures

### What you see

- A formatted editor with a small toolbar: bold, italic, underline, link,
  bulleted and numbered lists, quote, inline code, and clear formatting.
  No font or colour pickers (Mimestream does not have them either; mail
  you write should look like mail). Markdown-style shortcuts while typing
  (`**bold**`, `- list`, `1. list`) and the usual `⌘B` `⌘I` `⌘K`.
- Pasting formatted text keeps its structure (headings become bold lines,
  lists stay lists) and loses fonts, colours and sizes. Pasting an image
  attaches it inline.
- Reply quotes the original as a collapsed block ("···"), formatted, the
  way Gmail and Mimestream do; your text goes above it. Reply all,
  forward and new message share the one composer.
- A signature per account, set in the account's settings (formatted,
  with an image allowed). Inserted above the quote on reply, at the end on
  new mail. A "no signature" choice per message. Decision 3 asks whether
  the signature should also have a per-alias variant.
- The composer can pop out into its own window (`⌘⇧O`), so a long reply
  can sit beside the inbox. Escape still closes-and-saves.
- Plain text stays available: a toggle per message ("Plain text") for
  mailing lists and people who prefer it; the draft remembers.

### Editor choice

TipTap (ProseMirror) with StarterKit, Link, Underline, Placeholder and
Image. Reasons: it produces clean HTML we control, has first-class paste
rules, works in WKWebView, is used in enough mail-like products that the
quirks are known, and is ~70 KB gzipped. Lexical is the alternative; it is
lighter but its HTML export is weaker and its mail-quoting story needs
more custom work. A plain `contenteditable` is ruled out: every hand-rolled
editor eventually meets a paste it did not expect.

### Backend

- `Draft` grows `body_html: Option<String>`, `signature: SignatureChoice
  { account | none | <aliasId> }`, `plain_text: bool`. `body_text` stays and
  is derived from the HTML on save (a deterministic HTML-to-text in Rust,
  `riddle_mail::mime::text_of_html`, extending what the sanitizer's
  `ammonia` walk already does: paragraphs to blank lines, lists to `- `,
  links to `text <url>`, blockquotes to `> `). The derivation is in Rust so
  the CLI and the Director produce the same plain part.
- `outgoing_from_draft` sets `body_html` when the draft is not plain text;
  `build_rfc822` already emits `multipart/alternative` for it. Inline
  images become `multipart/related` with `cid:` parts (section 6 covers
  attachments generally).
- The HTML is sanitized on `create_draft` / `update_draft` with a stricter
  allowlist than display (no `style` attributes except the quote's border,
  no classes except `gmail_quote`-style markers, no remote images unless
  they came from the quoted message). What is stored is what is sent.
- Quoting: the reply's quote is the original's *sanitized* HTML wrapped in
  `<blockquote class="riddle_quote">` under the attribution line, built in
  Rust (`riddle_mail::compose::quote_html`) so a reply started from the
  CLI or by the Director quotes the same way. The original's blocked remote
  images stay blocked in the quote (placeholders are stripped, not sent).
- Signatures: `Dig` grows `signature: Option<Signature { html, text }>`;
  `update_dig` saves it. Inline signature images are stored as draft
  attachments at insert time.
- Gmail's own draft mirror (`provider_id`) continues to work: the mirrored
  draft is the full MIME, so a draft started in Riddle shows formatted in
  Gmail.

### Tests

`a_reply_quotes_the_sanitized_original_under_an_attribution_line`,
`the_plain_part_is_derived_from_the_html_with_lists_and_links_kept_readable`,
`pasted_html_loses_fonts_and_colours_and_keeps_lists`,
`a_draft_in_plain_text_sends_no_html_part`. Frontend: toolbar state follows
the selection; the signature is inserted once, not on every autosave.

### Size

Large. Five to seven sessions: the editor integration is two, the Rust
quoting and text derivation two, signatures and pop-out one or two.

## 6. Attachments on the way out

### What you see

- Drop files on the composer, use the paperclip, or paste. Each shows as a
  chip with name, size and a remove button; images pasted inline appear
  in the body.
- Forward carries the original's attachments as chips you can remove.
- Over Gmail's 25 MB limit, the Send control is disabled with the reason
  ("Attachments total 31 MB; Gmail's limit is 25 MB") and a one-click
  "Share with Drive instead" is *not* offered (out of scope; see risks).
- Sending shows upload progress in the toast when the total is over 5 MB.

### Backend

- `Draft` grows `attachments: Vec<DraftAttachment { id, filename, mime_type,
  size_bytes, inline: Option<content_id>, source }>` where `source` is
  `Local` (bytes in `dataDir/drafts/<draftId>/<id>`) or `Forwarded {
  message_id, attachment_id }` (fetched through section 4's cache at send
  time, never copied twice).
- New Actions: `add_draft_attachment { digId, draftId, path | bytes,
  inline? }` and `remove_draft_attachment { digId, draftId, attachmentId }`,
  both `InPlaceUndo`, Low risk. `delete_draft` removes the directory;
  `send_message` removes it after a successful send. A boot-time sweep
  deletes directories with no draft row.
- `OutgoingMessage` grows `attachments: Vec<OutgoingAttachment { filename,
  mime_type, bytes, inline_cid }>`; `build_rfc822` emits
  `multipart/mixed` around the `alternative`/`related` body. Base64 with
  76-column lines.
- Gmail: `messages.send` with the raw body is fine to ~35 MB total request;
  above 5 MB use the resumable upload (`uploadType=resumable`), which also
  gives progress. The quota cost is 100 units either way.
- The provider's draft mirror (`drafts.update`) carries attachments too, so
  a draft with files survives a Riddle reinstall as a Gmail draft. This
  makes every autosave upload the files again; mitigate by mirroring the
  draft to Gmail at most every 30 s and on close, not on every keystroke.

### Tests

`a_forwarded_attachment_is_fetched_once_and_sent_with_the_original_name`,
`the_total_over_the_limit_disables_send_with_the_reason`,
`an_inline_image_is_sent_as_a_related_part_referenced_by_cid`,
`deleting_a_draft_removes_its_files_and_a_sweep_removes_orphans`.

### Size

Medium. Three to four sessions, after section 5.

## 7. Recipients: autocomplete and the From picker

### What you see

- To, Cc and Bcc are chip fields. Typing shows suggestions from everyone
  you have written to or heard from: name, address, and a small gloss
  ("3 threads this month", "never written to"). Arrow keys and Enter pick;
  comma or Tab commits a typed address; backspace edits the last chip.
- A sender Riddle has seen fail authentication or that you marked
  Contamination is still offered (you may be writing to tell them) but
  carries a warning chip.
- **From** lists the account and its aliases. On reply it defaults to the
  address the message was sent to, when that is one of yours.

### Backend

- A new read `suggest_recipients { q, digId?, limit = 8 } -> Recipient[]`
  over `repo::people::search`, ranked by `relationship_strength`, then
  `messages_to`, then `last_contact_at`; `automated` and `mailing_list`
  people sink below the rest rather than disappear; the Dig's own
  addresses are excluded. Deterministic ranking, in Rust, with a test
  corpus. No Google Contacts call: People already knows everyone you have
  exchanged mail with, and the `contacts` scope is a second consent.
- **Aliases** without a new OAuth scope: derived from sent mail. Any
  `From:` address on a message carrying `SENT` that is not the account's
  primary is an alias the account can send as (Gmail only accepts
  configured send-as addresses, so this is sound). Stored on the Dig as
  `aliases: Vec<Alias { email, name, source: derived | manual }>`,
  refreshed by sync when a sent message lands. `update_dig` lets you add
  one by hand (for an alias you have not used yet) and set a display
  name. `ProviderProfile.aliases` is already in the trait; the Gmail
  implementation fills it from the store rather than the settings API.
  Decision 4 asks whether to add the `gmail.settings.basic` scope later
  for the authoritative list and Gmail's own signature per alias.
- `Draft` grows `from: Option<Address>` (None = account primary).
  `outgoing_from_draft` refuses an address that is not the account's or
  one of its aliases (`invalid`, with the reason).

### Tests

`suggestions_rank_people_you_reply_to_above_senders_who_only_write`,
`an_alias_is_learned_from_a_sent_message_and_offered_in_from`,
`a_reply_to_an_alias_is_sent_from_that_alias`,
`a_from_address_that_is_not_yours_is_refused`.

### Size

Medium. Two to three sessions.

## 8. Undo send and send later

### What you see

- Press Send. The composer closes, a toast says "Sending in 10 s · Undo".
  Undo reopens the composer with the draft intact. After 10 s the toast
  becomes "Sent" (and the Activity row exists). The delay is a setting:
  off, 5, 10, 20, 30 s. Default 10.
- **Send later** (`⌘⇧Enter` or the arrow on Send): tomorrow morning, Monday
  morning, or a date and time. Scheduled mail is listed under a new
  **Outbox** place in the mail column with the send time; opening one
  reopens the composer and cancels the schedule.
- The two-step confirmation that exists today ("Send… shows the real
  recipients") is kept for the Director and for the CLI, and for you when
  the delay is off. With a delay on, the delay *is* the confirmation.

### Backend

- `Draft` grows `send_at: Option<DateTime<Utc>>` and `sending: bool`.
- `send_message` changes shape: with `sendAt` (or the undo-send delay
  from settings) it marks the draft scheduled and enqueues a durable job
  (`JobKind::SendScheduled { digId, draftId }`, due at `send_at`; §54
  durable background work, survives restart). Its `confirmation_for`
  returns `InPlaceUndo` when the principal is the user and the delay is
  on, `TwoStep` otherwise (the hook exists:
  `Action::confirmation_for`). The Action is `reversible` while the draft
  is scheduled: `undo` is `cancel_send`, which clears `send_at` and
  reopens the draft; after the job has sent, undo fails with "already sent
  at 14:02".
- `cancel_send { digId, draftId }` is also a first-class Action for the
  Outbox list and the Director.
- The job does the send that `send_message` does today (provider draft
  first, then raw), records Activity under the user as actor with the
  original Activity as provenance, and emits `MessagesChanged`.
- **If Riddle was not running when a send came due**, the job runs on the
  next launch and sends, and the toast says "Sent 1 message that was
  waiting while Riddle was closed." Decision 2 asks whether you want that
  or a hold.
- The egress gate (§58) still applies: an Expedition that read untrusted
  content cannot schedule a send without approval.

### Tests

`a_send_with_a_delay_schedules_and_undo_within_the_delay_reopens_the_draft`,
`a_scheduled_send_due_while_closed_runs_on_the_next_boot`,
`undo_after_the_job_sent_fails_with_the_time_it_went`,
`the_user_with_a_delay_gets_in_place_undo_and_the_director_gets_two_step`.

### Size

Medium. Two to three sessions.

## 9. Freshness: new mail within 15 seconds

### Today

`ops.rs:611` ticks an `IncrementalSync` for every account every 45 s. Each
tick is one `history.list` (2 quota units) plus fetches for what changed.
Gmail's push notifications need a Pub/Sub topic and a public HTTPS endpoint,
which a local app does not have; IMAP IDLE would be a second protocol.

### Design: adaptive polling that follows you, not the window

The cadence is chosen from what the Mac knows about you, read every tick
by a small `Presence` service in `riddle-app` (the Tauri shell supplies the
signals; the policy is Rust and tested with a fake clock):

| state | how it is known | poll | why |
|---|---|---|---|
| **Active** | system input in the last 2 min (`CGEventSourceSecondsSinceLastEventType`, so typing in another app counts) | 10 s | you may be waiting for a reply |
| **Away** | no input for 2 to 30 min, display on | 1 min | you stepped away; nothing is urgent to the second |
| **Idle** | no input for over 30 min, or display asleep (`NSWorkspace` screen-sleep notifications) | 5 min | the Mac is on, you are not there |
| **Quiet hours** | a window you set, default 23:00 to 07:00, overriding the above while there is no input | 15 min | overnight; the brief at 07:00 covers what came |
| **Asleep** | the Mac is asleep | none; one sync on wake | the existing sleep detector already does the wake sync |
| **On battery below 20 %** | `IOPSCopyPowerSourcesInfo` | one tier slower than the state says | the battery outlasts the inbox |

Rules on top of the table:

- **Any input snaps to Active and syncs at once** if the last poll is older
  than 10 s. Coming back after an hour means current mail within a second
  or two, not after the next tick.
- **Event-driven syncs** regardless of state: window focus, after a send,
  after any outbox drain (so a change you make and its echo are reconciled
  together), and on `refresh_now`.
- **Notifications are unaffected** by the tier: a Find that qualifies to
  interrupt still interrupts when the slower poll finds it. Quiet hours
  here are about polling; the notification brief has its own times
  already (`settings.notifications.briefTimes`).
- A poll that finds nothing costs 2 quota units and no store writes (the
  engine already skips the label rewrite on a quiet poll). Active polling
  for two accounts is 24 units a minute of 6,000; a day of mixed use is
  under 10,000 units, where Mimestream-style IMAP IDLE would hold a
  connection open all day for the same result.

Settings, kept to two controls: "Check for mail while you are here: every
10 s / every minute / only when I ask" (default 10 s) and "Quiet hours:
from … to …" (default 23:00 to 07:00; a switch turns them off). The
other tiers are not settings; they follow from the first. The Task Centre
shows the state it is in and when it last heard from Gmail ("Idle, checking
every 5 min · heard 2 min ago").

### Later, if 10 s is not enough

Gmail's push through a tiny relay (Cloud Run receiving Pub/Sub, Riddle
holding a WebSocket to it) is possible and private enough (the
notification carries only the history id), but it is infrastructure with
a bill and a secret. Not proposed now.

### Tests

`the_poll_cadence_follows_system_input_display_sleep_and_quiet_hours`,
`input_after_an_hour_away_syncs_at_once_and_returns_to_ten_seconds`,
`quiet_hours_do_not_delay_a_find_that_qualifies_to_interrupt`,
`a_send_and_an_outbox_drain_each_trigger_a_sync`. The ticker and the
presence signals are driven by the fake clock already used by the engine
tests; the macOS calls sit behind a trait with a scripted double.

### Size

Small to medium. Two sessions; the macOS presence calls are the new part.

## 10. Being a Mac app for eight hours a day

Most of this exists and is waiting on a signed build or a decision.

- **A signed local build** for your own use: `pnpm tauri build --debug
  --bundles app` plus `scripts/run-signed.sh`'s identity gives a Dock app
  with the real icon, launch at login, and a keychain entry that survives
  rebuilds. Document the two commands in README as "Daily build". No new
  code.
- **Notifications**: on macOS 26 they go through `osascript`
  (`src-tauri/src/system.rs`), which means no click-to-open and no
  actions. The planned Swift `UNUserNotificationCenter` helper
  (ARCHITECTURE "Notifications") is still the fix; click opens the Find or
  the message. One to two sessions, needs the signed build to test.
- **Updater**: wired, waits on the signing key and the first release. For
  a one-person daily driver it can wait; a rebuild is a `pnpm tauri build`.
- **Open message in its own window** (`⌘O` on a row, double-click): a
  second webview window on the `/message/<dig>/<id>` route; the shell
  already routes it. Half a session.
- **Print** (`⌘P`): the message iframe's `window.print()`; WKWebView shows
  the system print sheet. Small.
- **Calendar invites**: `has_calendar_part` is already a Sift fact and the
  Attend Find exists. The message page gets an invite card (title, when,
  where, organiser, your status), parsed in Rust from the `text/calendar`
  part, with **Open in Calendar** (saves the `.ics` to the cache and opens
  it) now, and Accept / Tentative / Decline later: those are iMIP replies,
  a `METHOD:REPLY` ics sent to the organiser through `send_message`, which
  Google Calendar honours. One session for the card and Open; one or two
  for replies. Decision 6.
- **Spell check**: WKWebView underlines misspellings in editable fields
  natively; the composer keeps `spellCheck` on. Nothing to build.

## 11. The Director does all of this too

"Reply to Janice saying thanks and mark all the other messages read" must
work, and must go through the same Actions, confirmations, Activity rows
and undo as the keys do. Nothing in this plan gives the Director a path of
its own; the work is making sure each new capability is *reachable* and
*safe* from a sentence.

### How the Director reaches an Action today

`riddle_agent::tools::director_tools` offers every registered Action that
is not `user_only` and not on `NEVER_DIRECTOR`, each described with its
risk line ("mutating, reversible, queues the matching mailbox change, risk
low, confirmation in_place_undo"). The Action layer, not the tool list,
decides whether a call runs: by the Dig's autonomy rung against the
Action's floor, by the confirmation tier, and by the egress rule once the
task has read mail. A call that may not run comes back
`needs_confirmation` and becomes a proposal card in the Director page
(`ProposalsPanel`: Apply `1`, Adjust `2`, Decline `3`), which survives a
restart because `list_pending` is the truth.

So a new Action is reachable the moment it is registered. What it does
*not* get automatically, and what each feature in this plan must add:

1. **An argument schema** in `tools::known_properties`. Without one the
   model sees `{"type":"object"}` and guesses. Every Action in sections 3
   to 8 gets an entry: `mark_read`, `mark_unread`, `star_messages`,
   `move_to_trash`, `report_spam`, `not_spam`, `add_draft_attachment`,
   `remove_draft_attachment`, `cancel_send`, and the new `send_message`
   and `create_draft` arguments (`sendAt`, `from`, `bodyHtml`,
   `signature`).
2. **Redaction keys** in `tools::KEEP_KEYS` for the new identifiers
   (`attachmentId`, `aliasId`, `sendAt`, `starred`), so the conversation
   record and Activity keep ids and lose text.
3. **Read tools** the sentence needs. The read tool list is a fixed enum
   of twelve; it grows by four:
   - `find_people { q, digId? }`: "Janice" to an address, from
     `repo::people::search` with the same ranking as the composer's
     autocomplete (section 7). Returns name, address, relationship,
     last contact; carries no mail content, so it does not flip the
     untrusted flag.
   - `list_drafts { digId? }` / `get_draft { digId, draftId }`: so the
     Director can finish a draft you started ("send the draft to Janice I
     was writing"), and can show you what it wrote before proposing to
     send it. Draft bodies are the user's words, so these are
     `carries_mail` and redacted in the record.
   - `list_scheduled {}`: the Outbox, for "cancel the message I scheduled
     for tomorrow".
   - `list_attachments` is not needed: `get_message` already returns
     `attachments` metadata. Attachment *bytes* are never a tool; the
     Director reasons about names, types and sizes only.
4. **Prompt guidance** for composing (in the versioned system prompt): the
   Director writes `bodyText` (and `bodyHtml` only when asked for
   formatting); it never writes the quote, the signature or the
   attribution line (Rust adds those from the draft's `inReplyTo` and
   `signature`, exactly as for a typed reply); it addresses people by the
   address `find_people` returned, never one it read in a mail body
   (control against reply-to spoofing in untrusted content); it proposes
   one send per request unless told otherwise.

### The example, step by step

Conversation scoped to the Work account; the Dig's autonomy is **Act**.

| step | tool | what happens |
|---|---|---|
| 1 | `find_people { q: "Janice" }` | one match with strong relationship; trusted result |
| 2 | `search { query: "from:janice@…", limit: 5 }` then `get_thread` | finds the latest thread; **the task is now `read_untrusted`** |
| 3 | `create_draft { digId, draft: { threadId, inReplyTo, to: [janice], subject: "Re: …", bodyText: "Thanks, Janice." } }` | `create_draft` is Low risk, reversible, autonomy Act: it **runs**. The draft exists, mirrored to Gmail drafts, Activity "Director created a draft" with provenance = this conversation and turn |
| 4 | `send_message { digId, draftId }` | egress after untrusted content: **approval required regardless of rung**. Returns `needs_confirmation`; a proposal card appears |
| 5 | `list_messages { digId, place: "mailbox:INBOX", filter: { unread: true } }` | ids of the unread inbox mail, Janice's thread excluded by the Director |
| 6 | `mark_read { digId, messageIds: [41 ids] }` | Low risk, projected, autonomy Act: **runs**. 41 rows lose `UNREAD` at once; 41 outbox writes queue to Gmail; one Activity row "Director marked 41 messages read" with Undo |
| 7 | `DirectorDone` | the turn's reply says: "Draft to Janice ready to send (card above). Marked 41 other messages read; Undo is on the Activity row." |

The card for step 4 is the **send card** (new, beside the Mesh proposal
card): From, To/Cc, subject, the body as it will go (with the quote
collapsed and the signature shown), attachments if any, and the
reason the Director needs approval ("The Director read mail in this task,
so sending needs your approval"). Buttons: **Send** (`1`; with the undo-send
delay on, the send is scheduled like any other and the toast offers Undo),
**Edit** (`2`; opens the composer on the same draft, the proposal stays
pending and is applied by the composer's own Send), **Decline** (`3`;
deletes the draft unless you started it, records the decline).

If the Dig were at **Suggest**, step 3 and step 6 would also come back as
cards: "Create a draft to Janice" and "Mark 41 messages read", applied
with `1` each or **Apply all** (new: applies every pending proposal from
one turn in order, stopping at the first failure). At **Observe** the
Director describes what it would do and proposes nothing. At **Trusted**
nothing changes for sends after untrusted reads: approval is still
required (§58, control 3).

### Rules this adds

- **Composed text is sanitized like a paste.** `bodyHtml` from any
  principal goes through the composer's strict allowlist in
  `create_draft` / `update_draft`. The Director cannot inject a remote
  image or a form.
- **Agents never name a local path.** `add_draft_attachment` accepts
  `path` only from the user principal (the app or the CLI run by you);
  the Director may attach by reference (`source: Forwarded { messageId,
  attachmentId }`), which is "forward the PDF from Janice's mail". A
  path from an agent is refused with the reason, before any pending
  confirmation could store it (the same rule `user_only` Actions use).
- **Bulk has a size at which it asks.** `mark_read`, `mark_unread`,
  `star_messages`, `move_to_trash`, `archive_messages` and
  `report_spam` take `confirmation_for` by count: up to 200 messages
  `InPlaceUndo`; above that `TwoStep` with the count in the preview, for
  every principal. "Mark everything read" over 3,000 messages gets a
  card that says 3,000.
- **Trash and spam from an agent need Trusted.** Their floors are
  `Autonomy::Trusted`; at Act they propose. Read, unread, star, archive,
  label and snooze have the floor `Act` like today's archive.
- **One turn, one Undo.** Activity rows from one Director turn share the
  turn's provenance; the Director page shows them under the turn with
  Undo on each and **Undo this turn** (new), which undoes them newest
  first and stops at the first that cannot be (a send that went).
- **Drafts the Director writes are drafts.** They appear in the composer
  and in Gmail's Drafts like yours, with `provenance = Director` on the
  Activity row, not on the draft. You can finish one by hand.
- **The dev build's Hold / Ask / Allow** gates the Director's outbox
  writes and sends the same as yours.

### CLI and MCP

The CLI gains verbs over the same Actions: `riddle mail read|unread|star|
trash|spam <ids…>`, `riddle draft new|reply|attach|send`, `riddle outbox
list|cancel`. They are the test harness for the Director tools as much as
a surface of their own. MCP exposes the four new reads first (§10:
read-only first), then the mutating Actions under the same autonomy and
confirmation rules.

### Tests

With `ScriptedLlm` and the fixture provider:
`a_reply_after_reading_mail_proposes_the_send_and_runs_the_mark_read_at_act`,
`at_suggest_both_become_cards_and_apply_all_runs_them_in_order`,
`an_agent_that_names_a_local_attachment_path_is_refused_before_pending`,
`marking_more_than_two_hundred_messages_read_asks_with_the_count`,
`the_director_addresses_the_person_find_people_returned_not_an_address_in_the_body`,
`undo_this_turn_undoes_newest_first_and_stops_at_the_sent_message`,
`director_html_in_a_draft_is_sanitized_to_the_composer_allowlist`.

### Size

Small per feature, because each stage in section 15 carries its own
schema, redaction and tests. The send card, `find_people`, Apply all and
Undo this turn are the shared pieces: two to three sessions, in M3.

## 12. Shortcut table after this work (`messages` scope)

| key | action | status |
|---|---|---|
| `c` | compose | exists |
| `r` / `a` / `f` | reply / reply all / forward | `a` new |
| `e` | archive (Filed) | exists |
| `#` | Spoil | exists |
| `!` | Contamination | exists |
| `backspace` / `delete` | Trash | new |
| `shift+i` / `shift+u` | read / unread | new |
| `shift+s` | star | new |
| `s` | snooze | exists |
| `l` | Stratum | exists |
| `shift+f` | follow up by | exists |
| `space` on an attachment chip | Quick Look | new |
| `⌘O` | open in its own window | new |
| `⌘P` | print | new |
| `⌘⇧O` (composer) | pop out | new |
| `⌘Enter` / `⌘⇧Enter` (composer) | send / send later | new |

Every row goes into `SHORTCUTS` so the `?` sheet and the palette carry it.

## 13. Data model summary

```
Draft        + body_html: Option<String>
             + plain_text: bool
             + from: Option<Address>
             + signature: SignatureChoice
             + attachments: Vec<DraftAttachment>
             + send_at: Option<DateTime<Utc>>, sending: bool
Dig          + aliases: Vec<Alias>
             + signature: Option<Signature>
Settings     + compose: { undoSendSeconds: 0|5|10|20|30, markReadAfter: 'never'|'at_once'|'1s'|'3s' }
             + sync: { activeCadence: '10s'|'1m'|'manual', quietHours: { enabled, from: 'HH:MM', to: 'HH:MM' } }
OutgoingMessage + attachments: Vec<OutgoingAttachment>
MailProvider + get_attachment(), + untrash() (default via labels)
Dig store    + attachment_cache table
index kv     + images.allow:<domain>
```

All crossing types derive `ts_rs::TS`; `cargo test -p riddle-core`
regenerates the bindings. Store migrations are additive.

## 14. New and changed Actions

| action | tier | risk | undo |
|---|---|---|---|
| `mark_read`, `mark_unread` | None / InPlaceUndo | Low | yes |
| `star_messages` | InPlaceUndo | Low | yes |
| `move_to_trash` | InPlaceUndo | Medium | yes (untrash) |
| `report_spam`, `not_spam` | InPlaceUndo | Medium / Low | yes |
| `add_draft_attachment`, `remove_draft_attachment` | InPlaceUndo | Low | yes |
| `send_message` (changed) | InPlaceUndo with delay, else TwoStep | High | yes while scheduled |
| `cancel_send` | InPlaceUndo | Low | re-schedules |
| `update_dig` (changed) | existing | | carries aliases and signature |

Floors for agents: read, unread, star, archive, label, snooze at `Act`;
trash and spam at `Trusted`; send always approval-gated after an
untrusted read. Bulk over 200 messages escalates to `TwoStep` for every
principal.

Reads: `fetch_attachment`, `suggest_recipients`, `list_scheduled`,
`parse_invite`; Director read tools `find_people`, `list_drafts`,
`get_draft`, `list_scheduled`.

## 15. Order of work

Each stage is independently useful and merges to `main` when done
(worktrees are fine; nothing stays on a branch).

| stage | contents | sections | after it |
|---|---|---|---|
| **M1 Fast actions** | unread in lists, mark read on open, read/unread/star/trash/spam Actions and keys, reply-all key, adaptive polling; Director schemas and bulk-count tiers for the new Actions | 3, 9, 11 | Triage lives entirely in Riddle, by key or by sentence; replies still in Mimestream |
| **M2 Files in** | attachment open / Quick Look / save, inline images, Spoil confirmation | 4 | Reading lives entirely in Riddle |
| **M3 Writing** | rich-text composer, quoting, signatures, plain-text toggle, recipient chips and autocomplete, From with aliases; `find_people`, the send card, Apply all, Undo this turn | 5, 7, 11 | **Mimestream can be quit** for everything but mail with files; "reply to Janice saying thanks" works |
| **M4 Files out and sending** | outgoing attachments, forward with files, undo send, send later, Outbox place; agent attach-by-reference, `list_scheduled` | 6, 8, 11 | **Mimestream can be uninstalled** |
| **M5 Mac polish** | daily signed build documented, Swift notifications, own-window, print, invite card; CLI verbs and MCP reads | 10, 11 | It feels native |

Every stage ships its Director tools and their scripted tests with it,
not after; a capability that only a key can reach is not done.

Rough total: eighteen to twenty-five sessions. M1 and M2 are two weeks of
evenings; M3 is the long one.

## 16. Decisions I need from you

1. **Keys**: keep Riddle's `s` = snooze and add `shift+s` = star, or adopt
   Gmail's `s` = star and move snooze to `b`? (I recommend keeping `s` as
   it is; you have learned it.)
2. **A scheduled send due while Riddle was closed**: send on next launch
   with a toast (recommended; it is what you asked for when you pressed
   Send), or hold it in the Outbox and ask?
3. **Signatures**: one per account (recommended to start), or one per
   alias as well?
4. **Aliases**: learn them from sent mail only (no new consent), or add the
   `gmail.settings.basic` scope now for Gmail's authoritative list? (Learn
   first; the scope can come later without rework.)
5. **"Always load images from this sender"**: wanted, or keep images
   blocked with the per-message button only?
6. **Calendar invites**: card with Open in Calendar only (M5), or also
   Accept / Decline replies from Riddle?
7. **Trash key**: `backspace` for Trash matches Mail.app and Mimestream.
   Gmail uses `#` for trash, which Riddle uses for Spoil. Fine as proposed?
8. **Editor**: TipTap as recommended, or do you have a preference?
9. **Undo-send default**: 10 s?
10. **Quiet hours default** 23:00 to 07:00 with a 15-minute poll, or no
    polling at all overnight (one sync at the first input of the day)?
11. **Agent floors**: read/unread/star/archive/label/snooze run unprompted
    at Act, trash and spam only at Trusted (recommended). Or should trash
    run at Act too, since Gmail keeps it 30 days and undo exists?
12. **Bulk threshold**: 200 messages before an agent's (or your) bulk
    action asks with the count. Higher? Lower?
13. **Declining a send card** written by the Director deletes its draft
    (recommended; it was its idea), but keeps a draft you started.
    Agreed?

## 17. Risks and what is deliberately out

- **Gmail's draft mirror with attachments** re-uploads files on each
  autosave unless throttled; the 30 s mirror cadence is the mitigation,
  and a reinstall mid-edit could lose up to 30 s of typing (not the files).
- **TipTap in WKWebView**: IME composition and paste from Pages/Word have
  known rough edges; the paste rules will need a corpus of real pastes.
- **Attachment cache on disk** holds unencrypted copies of what Gmail
  holds; the cache dir is per-user and excluded from backups
  (`com.apple.metadata:com_apple_backup_excludeItem`), and the size cap
  bounds it. SQLCipher for the store remains a separate decision.
- **Out of scope here**: Drive links for large files, Google Contacts
  sync, multiple signatures per alias beyond decision 3, S/MIME, read
  receipts, templates, Gmail's "important" marker as a user action
  (Riddle has Importance of its own), a unified inbox across providers
  other than Gmail (Gmail First, §16).
