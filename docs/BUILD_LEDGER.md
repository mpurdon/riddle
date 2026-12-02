# Build ledger

One row per commit. Time is wall-clock minutes between commits; tokens are read
from the session transcript by `scripts/usage.py` (output tokens, and total
input including cache writes and reads); turns are assistant messages; agents
is the number of subagents that contributed in the window. A summary is
appended at the end of the build.

Caveat: the session transcript records subagent output tokens as a
streaming placeholder, so `scripts/usage.py` estimates subagent output from
content length (chars / 3.5) and says so in the trailer. Rows before a55db67
used the raw placeholder for the five parallel tracks and undercount their
output; the closing summary recomputes every window from the transcript with
the estimate applied.

| # | subject | min | output tok | input tok | turns | agents |
|---|---|---|---|---|---|---|
| 1 | chore: repository skeleton, build ledger and agent rules | 12 | 22885 | 3298128 | 34 | 0 |
| 2 | feat(core): domain model, typed errors, store and observability foundation | 19 | 104390 | 4908615 | 24 | 0 |
| 3 | feat(desktop): Tauri shell, instrumented IPC, developer commands, Action runtime | 12 | 34420 | 6202961 | 22 | 0 |
| 4 | docs: build plan, IPC command spec, Conversation types and Director events | 4 | 13582 | 920256 | 3 | 0 |
| 5 | chore: CI and release workflows, version check, contributing, security, changelog, troubleshooting | 9 | 37737 | 17428112 | 153 | 5 |
| 6 | feat(app): riddle-app headless core with read services, event bridge, read commands and invoke_action | 6 | 18165 | 11199671 | 60 | 5 |
| 7 | feat(cli,mcp): riddle CLI twin and MCP stdio server over the shared core | 6 | 15284 | 8769678 | 36 | 5 |
| 8 | chore(ledger): estimate subagent output tokens from content; document the caveat | 1 | 5214 | 1925402 | 6 | 1 |
| 9 | feat(app): command router and loopback dev bridge (HTTP + SSE) for automation; riddle bridge; tray, close-to-hide, focus refresh | 12 | 122946 | 15869692 | 54 | 5 |
| 10 | feat(ai): LLM boundary on Bedrock, escalation refiner, Director tool loop, Expeditions, privacy | 13 | 174353 | 27179661 | 81 | 5 |
| 11 | chore(build): line-tables debuginfo and none for dependencies (22 GB target → 1.2 GB); DirectorReads over app read services | 8 | 66242 | 13648894 | 35 | 4 |
| 12 | feat(app): attach the AI boundary — Bedrock LLM, escalation refiner, Director, Expeditions; usage rows to the index store; director_send | 3 | 17589 | 9107088 | 22 | 4 |
| 13 | feat(mail): provider trait, fixture mailbox, Gmail client and OAuth, sync engine, projection outbox, people, context, search | 4 | 22132 | 8699208 | 22 | 4 |
| 14 | feat(sift): Signal registry and Sets, Jev judge with SSM key, Mesh DSL and simulation, the Sift pipeline, Finds and Temporal Sift | 4 | 30858 | 9987017 | 25 | 4 |
| 15 | feat(app): domain assembly, judge attachment, the processing engine, end-to-end and live tests | 19 | 72263 | 58337102 | 120 | 2 |
| 16 | feat(ops): settings with compatibility tests, durable job queue and scheduler, Activity ledger and the undo engine | 1 | 1356 | 2289398 | 4 | 1 |
| 17 | feat(app): settings, job runner and undo wired; boot sequence; headless serve; desktop boots the core | 10 | 33215 | 21280270 | 36 | 1 |
| 18 | feat(ui): the React client — every product and Developer surface against runtime-faithful mocks | 0 | 276 | 586095 | 1 | 0 |
| 19 | feat: bridge transport in the client, Playwright against the real core, contract reconciliation, Director on Sonnet 4.5 | 13 | 24935 | 18341000 | 30 | 0 |
| 20 | style: rustfmt across the workspace; compat test expects the Sonnet 4.5 default | 4 | 1651 | 3211093 | 5 | 0 |
| 21 | feat: add_fixture_dig honours privacy; Mesh simulation preview verified against real history; README status and build plan updated | 6 | 9049 | 6511520 | 10 | 0 |
| 22 | feat: Sift Activity with provenance and Undo All; export/import Meshes, unsubscribe, compare_signal_versions; non-incremental builds | 12 | 24900 | 17635692 | 26 | 0 |

## Summary

The build ran from 01:05 to about 04:15 local time on 2026-09-22.

Build window 2026-09-22T04:55:00Z → 2026-09-22T07:49:53Z (2.9 h wall). First commit 2026-09-22 01:06:47 -0400, last 2026-09-22 03:49:47 -0400. 22 commits, 30 crates, 50,723 lines of Rust, 14,028 lines of TypeScript.

### Coordinator session (from the transcript)

| metric | value |
|---|---|
| assistant turns | 288 |
| tool calls | 286 |
| output tokens | 418,597 |
| fresh input tokens | 580 |
| cache writes | 666,696 |
| cache reads | 122,332,023 |

### Parallel tracks (harness-reported totals; transcript output estimated from content)

| track | wall min | tool uses | harness tokens | transcript output (est.) | cache writes | cache reads |
|---|---|---|---|---|---|---|
| A mail | 59 | 81 | 426,101 | 136,720 | 404,991 | 19,166,181 |
| B sift | 56 | 88 | 425,207 | 120,281 | 359,823 | 20,079,289 |
| C ai | 42 | 82 | 381,198 | 87,908 | 348,515 | 17,400,320 |
| D ops | 65 | 85 | 349,246 | 89,259 | 835,604 | 16,554,036 |
| E ui | 85 | 172 | 626,489 | 230,651 | 1,193,484 | 65,932,267 |

Tracks ran concurrently for about 1.5 h of wall time; their summed duration is 5.1 h. Harness-reported track tokens: 2,208,241.

### Everything together

Output tokens 1,083,416 (of which 650,721 estimated for subagents), fresh input 1,606, cache writes 3,809,113, cache reads 261,464,116, 801 assistant turns, 794 tool calls.

### Morning notes

- Tuning, not building, is the next step: on the fixture Dig the escalation rate is about 50% and the Unresolved rate about 38% against the §65 targets of ≤10% and ≤5%. The Spoil margin (0.15 above threshold), the GitHub Mesh's `ELSE → Escalate` route, and calibration from a labelled sample are the levers; the Shadow Period is designed to gather exactly that evidence.
- Escalation sends all 27 Signal definitions per call (~8k tokens); trimming to the Signals the Meshes in scope actually read would cut that cost several-fold.
- The deferred list in `docs/BUILD_PLAN.md` needs the Gmail OAuth client id before any real mailbox can be connected.

### External spend (from Riddle's own usage ledger and the live test output)

- Jev (TypeSafe): about 1,000 calls across the live tests, `riddle serve` and the dev instance, roughly $0.02 in total at $0.042 per million input tokens.
- Bedrock: Haiku 4.5 escalations at about $0.009 each (roughly 110 across all runs, about $1.0), plus two Director turns on Sonnet 4.5 (about $0.12) and Track C's live probes (under $0.01). Total external spend for the night is about $1.2.
- The escalation tail dominates, as ARCHITECTURE.md §18 predicted: the judge cost per message is two orders of magnitude below one LLM refinement.

| 27 | feat: rule packs, importance, sign-in codes, failed payments, Hold/Ask/Allow mailbox writes | 19961 | 3937814 | 1489649746 | 4134 | 56 |
| 28 | feat: Community and Creators, ahead of Payments and Social | 92 | 18892 | 11793370 | 23 | 0 |
| 29 | feat: say when an account is not syncing; Labels page with Gmail label names | 6896 | 52147 | 40119484 | 70 | 0 |
| 30 | fix: say when Gmail sign-in is not set up; signing in is not a mailbox write | 70 | 21372 | 28622247 | 45 | 0 |
| 31 | feat: mail column with labels and Topics; model comparison; one Sift per account | 1642 | 302503 | 201840741 | 375 | 0 |
| 32 | feat: Director audit trail, reads that fit, honest previews, named conversations | 764 | 190875 | 134714025 | 299 | 4 |
| 33 | feat: topic tags, finance_topic, and known threads and firms | 2801 | 68010 | 65196485 | 120 | 1 |
| 34 | feat: Shadow versions keep deciding; no-reply, stale Unresolved, career, tickets and deliveries | 165 | 60301 | 54963241 | 102 | 1 |
| 35 | feat: copy a message link from its page; passed-over routes read in words | 46 | 0 | 0 | 0 | 0 |
| 36 | feat: bookings wait for their days; lists of fact values; add to contacts; rules-changed resift; Bedrock credentials reread | 3067 | 311431 | 107501752 | 498 | 4 |
| 37 | feat: transfers that arrived are High; Copy subject beside the message link | 31 | 0 | 0 | 0 | 0 |
| 38 | feat: Bank and transfers decides before Security alerts; a passed-over route reads as what nearly happened | 69 | 0 | 0 | 0 | 0 |
| 39 | feat: Bookings takes a parking booking at .82; travel pack v4 | 21 | 0 | 0 | 0 | 0 |
| 40 | feat: a repeated account notice is one Find; core pack v3 | 6 | 0 | 0 | 0 | 0 |
| 41 | feat: Replaces: same subject, a series per thing renewing; core v4, money v8 | 48 | 0 | 0 | 0 | 0 |
| 42 | feat: series suggestions: the app notices Finds that pile up on one subject | 43 | 0 | 0 | 0 | 0 |
| 43 | feat: an engineering vendor's bill carries Engineering too; GitHub pack v3 | 5 | 0 | 0 | 0 | 0 |
| 44 | feat: sender suggestions: a new vendor is judged once and offered its list | 44 | 0 | 0 | 0 | 0 |
| 45 | fix: sender suggestions merge sibling subdomains and judge a frequent sender twice | 6 | 0 | 0 | 0 | 0 |
| 46 | refactor: suggestions cost nothing idle, keep honest verdicts, and read kinds from the lists | -33 | 0 | 0 | 0 | 0 |
| 47 | fix: invoice senders count the newest six again; a pack-recognised domain is no vendor offer | 8 | 0 | 0 | 0 | 0 |
| 48 | refactor: sender review reads the installed packs' detect domains and the invoice verdicts of each sender's newest six alone | 13 | 0 | 0 | 0 | 0 |
| 49 | perf: the Sift path reads four rows per message and one probe per idle pass; the Why card says why, the wizard says what it will do | 39 | 0 | 0 | 0 | 0 |
| 50 | feat: a user level hides the machinery, the first sync sorts within minutes and backfills history, and every pass says what it cost and why it degraded | 58 | 0 | 0 | 0 | 0 |
| 51 | feat: packs turn on from what the mail shows, the judge key is optional, every trace says what decided and can be previewed, and a pass judges six at a time | 45 | 0 | 0 | 0 | 0 |
| 52 | fix: a judge that could not resolve its key at start is attached again by housekeeping, not by a restart | 12 | 0 | 0 | 0 | 0 |
| 53 | feat: an Engineering pack: the search console, the cloud, the registrar and the coding tools are Engineering, with what to do about each | 25 | 0 | 0 | 0 | 0 |
| 54 | fix: Engineering pack v2: expiring things collapse per subject, incidents expire, a renewed certificate and a statement are Filed | 10 | 0 | 0 | 0 | 0 |
| 55 | fix: Engineering pack v3: a cost alert or a health notice is one Know, the newest of the same subject | 6 | 0 | 0 | 0 | 0 |
| 56 | chore: the repository names nobody's account: the dev AWS setup comes from .env, fixtures and the UX study use invented data, MIT license | 3208 | 1179848 | 480528457 | 1494 | 17 |
| 57 | perf(desktop): triage actions patch rows and return at once, events coalesce, settings apply ahead, Review runs in parallel | 183 | 0 | 0 | 0 | 0 |
| 58 | perf(core): a message's Sets are judged together, the judge retries a blip once and judge-less Unresolved return to Sift, one profile read per pass, indexed and set-based reads | 0 | 0 | 0 | 0 | 0 |
| 59 | perf(desktop): corrections save without a simulation, apply-to-past-mail shows what it checks, Unresolved rows carry their reason, the Task Centre says what boot is doing | 28 | 0 | 0 | 0 | 0 |
| 60 | perf(core): Mesh writes return at once, the apply plan is kept, held reasons ride on rows, boot reports its stage; first sync fetches bodies once, challengers opt in, the unused gates go, body work and inputs run off the async workers, Thread State reads twenty bodies | 0 | 0 | 0 | 0 | 0 |
| 61 | refactor: the simplify pass: the judge bounds its own calls, retryability is stamped at the source, update_mesh just saves, the apply plan is taken once, pack offers clear on change, boot can fail, the gates' shell is a budget, one profile helper and one id list | 34 | 0 | 0 | 0 | 0 |
| 62 | feat(mesh): a stranger's generic pitch and its bump are Spoil: cold_followup fact, generic_solicitation Signal, Unsolicited pitches in Core v5 | 2303 | 33318 | 14357714 | 66 | 0 |
| 63 | refactor(mesh): simplify pass: an OR reads as the branch that held, the Director and ARCHITECTURE know cold_followup, shorter comments | 6 | 10589 | 2039421 | 27 | 4 |
| 64 | feat(money): a statement-is-ready notice with no payment in it is Filed under Finance before Security sees it (Money v9) | 166 | 23096 | 7343429 | 44 | 0 |
| 65 | feat(core): a privacy or terms notice from Updates or Promotions is Filed under Notifications (Core v6) | 22 | 15753 | 4406377 | 22 | 0 |
| 66 | fix(ai): a Bedrock call that got no answer reloads the AWS profile, so a renewed SSO login reconnects without a restart | 11381 | 8279 | 1739336 | 19 | 0 |
| 67 | feat(mail): right-click a place in the mail column to open it, pin it or mark it all read (mark_place_read) | 90 | 20899 | 4764694 | 36 | 0 |
| 68 | feat: the daily driver: fast actions, files in and out, a rich composer, undo send and send later, adaptive polling, Mac polish, and the Director for all of it | 46912 | 1031609 | 167901803 | 676 | 9 |
| 69 | feat(director): a proposal that cannot work is refused when it is made, and one that fails at Apply goes back to the Director for a corrected card marked New | 2454 | 73963 | 19900608 | 107 | 0 |
| 70 | feat(mail): read once: closing a Find reads its mail, reading a Know Find closes it, e is Done; CI failures are one Find per branch; unread counts in the rail; Proposals only lists proposals | 538 | 172293 | 49507480 | 266 | 1 |
