/**
 * The typed command surface (docs/COMMANDS.md). One function per read
 * command; every mutation goes through `invoke`, which wraps the generic
 * `invoke_action` command so the Action layer stays the only path that
 * changes state (ARCHITECTURE.md §8). `confirm` re-invokes a PendingAction
 * with its id, which is how every confirmation tier completes.
 */
import { call } from './ipc'
import type { BenchOverview } from '@/bindings/BenchOverview'
import type { BenchRow } from '@/bindings/BenchRow'
import type { DirectorComparison } from '@/bindings/DirectorComparison'
import type { MailPlaces } from '@/bindings/MailPlaces'
import type { UnreadCounts } from '@/bindings/UnreadCounts'
import type { Suggestions } from '@/bindings/Suggestions'
import type { LabelSummary } from '@/bindings/LabelSummary'
import type { MailboxWritesState } from '@/bindings/MailboxWritesState'
import type { ActionInvocation } from '@/bindings/ActionInvocation'
import type { ActionMeta } from '@/bindings/ActionMeta'
import type { ActionOutcome } from '@/bindings/ActionOutcome'
import type { Activity } from '@/bindings/Activity'
import type { Conversation } from '@/bindings/Conversation'
import type { DecisionTrace } from '@/bindings/DecisionTrace'
import type { DecisionPreview } from '@/bindings/DecisionPreview'
import type { Dig } from '@/bindings/Dig'
import type { DigGroup } from '@/bindings/DigGroup'
import type { Draft } from '@/bindings/Draft'
import type { Recipient } from '@/bindings/Recipient'
import type { Expedition } from '@/bindings/Expedition'
import type { Explanation } from '@/bindings/Explanation'
import type { FetchedAttachment } from '@/bindings/FetchedAttachment'
import type { Find } from '@/bindings/Find'
import type { FindStatus } from '@/bindings/FindStatus'
import type { FindType } from '@/bindings/FindType'
import type { Mesh } from '@/bindings/Mesh'
import type { Message } from '@/bindings/Message'
import type { MessageSummary } from '@/bindings/MessageSummary'
import type { Page } from '@/bindings/Page'
import type { PageRequest } from '@/bindings/PageRequest'
import type { PendingAction } from '@/bindings/PendingAction'
import type { Signal } from '@/bindings/Signal'
import type { SignalEvaluation } from '@/bindings/SignalEvaluation'
import type { SimulationReport } from '@/bindings/SimulationReport'
import type { MeshOrder } from '@/bindings/MeshOrder'
import type { NamedListDef } from '@/bindings/NamedListDef'
import type { PackInfo } from '@/bindings/PackInfo'
import type { PackOffer } from '@/bindings/PackOffer'
import type { RuleCheckRow } from '@/bindings/RuleCheckRow'
import type { RuleSample } from '@/bindings/RuleSample'
import type { Stratum } from '@/bindings/Stratum'
import type { Summary } from '@/bindings/Summary'
import type { TaskCentre } from '@/bindings/TaskCentre'
import type { Thread } from '@/bindings/Thread'
import type { TrustStats } from '@/bindings/TrustStats'
import type { UsageSummary } from '@/bindings/UsageSummary'
import type { UserProfile } from '@/bindings/UserProfile'
import type {
  DevInfo,
  DiagnosticsBundle,
  DirectorSendResult,
  Invite,
  LogLine,
  MessageFilter,
  ProbeResult,
  Settings,
  TraceStats,
  UpdatePreview,
} from './types'

// ---------------------------------------------------------------------------
// Mutations

export interface InvokeOptions {
  digId?: string | null
  idempotencyKey?: string | null
  /** The user has already confirmed inline (a held button); the Action layer re-validates. */
  confirmed?: boolean
  /** For an Action that simulates before it acts; see `SIMULATION_TIMEOUT_MS`. */
  timeoutMs?: number
}

/**
 * A simulation runs over up to 50,000 messages per account. The flat
 * minute fired while the backend kept going, and the toast said "timed
 * out" about work that then finished.
 */
export const SIMULATION_TIMEOUT_MS = 5 * 60_000

export function invoke<T = unknown>(action: string, args: Record<string, unknown> = {}, opts: InvokeOptions = {}): Promise<ActionOutcome & { result: T }> {
  const invocation: ActionInvocation = {
    action,
    args,
    principal: { kind: 'user' },
    digId: opts.digId ?? (typeof args.digId === 'string' ? args.digId : null),
    idempotencyKey: opts.idempotencyKey ?? null,
    confirmed: opts.confirmed ?? false,
    pendingId: null,
  }
  return call<ActionOutcome & { result: T }>('invoke_action', { invocation }, { timeoutMs: opts.timeoutMs })
}

/** Re-invoke a pending action with its id: the Action layer re-validates and executes. */
export function confirm<T = unknown>(pending: PendingAction, opts: InvokeOptions = {}): Promise<ActionOutcome & { result: T }> {
  const args = (pending.args ?? {}) as Record<string, unknown>
  const invocation: ActionInvocation = {
    action: pending.action,
    args,
    principal: { kind: 'user' },
    digId: opts.digId ?? (typeof args.digId === 'string' ? args.digId : null),
    idempotencyKey: opts.idempotencyKey ?? null,
    confirmed: true,
    pendingId: pending.id,
  }
  return call<ActionOutcome & { result: T }>('invoke_action', { invocation }, { timeoutMs: opts.timeoutMs })
}

export const listActions = () => call<ActionMeta[]>('list_actions')
export const listPending = () => call<PendingAction[]>('list_pending')

// ---------------------------------------------------------------------------
// Reads

export const page = (cursor: string | null = null, limit = 50): PageRequest => ({ cursor, limit })

export const summary = (digId?: string | null) => call<Summary>('summary', { digId: digId ?? null })
export const taskCentre = () => call<TaskCentre>('task_centre')
export const listDigs = () => call<Dig[]>('list_digs')
export const listDigGroups = () => call<DigGroup[]>('list_dig_groups')

export const listMessages = (args: { digId?: string | null; filter: MessageFilter; page: PageRequest }) =>
  call<Page<MessageSummary>>('list_messages', { digId: args.digId ?? null, filter: args.filter, page: args.page })
export const getMessage = (digId: string, messageId: string) => call<Message>('get_message', { digId, messageId })
export const getThread = (digId: string, threadId: string) => call<Thread>('get_thread', { digId, threadId })
export const explain = (digId: string, messageId: string) => call<Explanation>('explain', { digId, messageId })
/** One attachment's bytes into the cache (Gmail on a miss) and where they are; `cached` says the second open read no provider. */
export const fetchAttachment = (digId: string, messageId: string, attachmentId: string) => call<FetchedAttachment>('fetch_attachment', { digId, messageId, attachmentId })
/** Every `cid:` part of a message as a data: URI, by content id (an HTML part comes as text/plain). */
export const inlineImages = (digId: string, messageId: string) => call<Record<string, string>>('inline_images', { digId, messageId })
// The shell's file commands: each takes a `path` from `fetchAttachment` and refuses anything outside the attachment cache.
export const openAttachment = (path: string) => call<void>('open_attachment', { path })
export const quickLook = (path: string) => call<void>('quick_look', { path })
export const saveAttachment = (path: string, to: string) => call<string>('save_attachment', { path, to })
export const saveAttachments = (items: { path: string; filename: string }[], dir: string) => call<string[]>('save_attachments', { items, dir })
/** A cached raster image as a data: URI for the chip's thumbnail; `invalid` for anything else. */
export const attachmentPreview = (path: string, mimeType: string) => call<string>('attachment_preview', { path, mimeType })
/** Today's rules run over the message without saving: the would-be decision beside the stored one, and a one-sentence diff. */
export const decidePreview = (digId: string, messageId: string) => call<DecisionPreview>('decide_preview', { digId, messageId })
/** The Priority inbox: what `settings.priorityInbox` chooses, OR-combined; the backend reads the settings itself. */
export const priorityInbox = (args: { digId?: string | null; page: PageRequest }) => call<Page<MessageSummary>>('priority_inbox', { digId: args.digId ?? null, page: args.page })
export const search = (args: { query: string; digId?: string | null; page: PageRequest; shadowOnly?: boolean }) =>
  call<Page<MessageSummary>>('search', { query: args.query, digId: args.digId ?? null, page: args.page, shadowOnly: args.shadowOnly ?? false })

export const listFinds = (args: { status?: FindStatus; findType?: FindType; digId?: string | null; page: PageRequest }) =>
  call<Page<Find>>('list_finds', { status: args.status ?? null, findType: args.findType ?? null, digId: args.digId ?? null, page: args.page })
export const getFind = (findId: string) => call<Find>('get_find', { findId })

export interface ActivityQuery {
  digId?: string | null
  actor?: string | null
  action?: string | null
  since?: string | null
  until?: string | null
  page: PageRequest
}
export const listActivity = (args: ActivityQuery) =>
  call<Page<Activity>>('list_activity', {
    digId: args.digId ?? null,
    actor: args.actor ?? null,
    action: args.action ?? null,
    since: args.since ?? null,
    until: args.until ?? null,
    page: args.page,
  })
export const getActivity = (activityId: string) => call<Activity>('get_activity', { activityId })

export const listMeshes = (includeDeleted = false) => call<Mesh[]>('list_meshes', { includeDeleted })
export const getMesh = (meshId: string, version?: number | null) => call<Mesh>('get_mesh', { meshId, version: version ?? null })
export const meshVersions = (meshId: string) => call<Mesh[]>('mesh_versions', { meshId })
export const parseMesh = (text: string) => call<Mesh>('parse_mesh', { text })
export const simulateMesh = (args: { text?: string; meshId?: string; version?: number; windowDays?: number }) =>
  call<SimulationReport>('simulate_mesh', { text: args.text ?? null, meshId: args.meshId ?? null, version: args.version ?? null, windowDays: args.windowDays ?? null }, { timeoutMs: SIMULATION_TIMEOUT_MS })

/** Every running Mesh with its graded spot checks. */
export const ruleCheck = () => call<RuleCheckRow[]>('rule_check')
/** Recent decisions a Mesh made, ungraded and one per sender first. */
export const ruleSamples = (meshId: string, limit = 10) => call<RuleSample[]>('rule_samples', { meshId, limit })
/** Every rule pack Riddle knows, with what it would do here. */
export const listPacks = () => call<PackInfo[]>('list_packs')
/** Packs the mail on hand matches, not installed and not declined: the Summary's offers. */
export const packOffers = (digId?: string | null) => call<PackOffer[]>('pack_offers', { digId: digId ?? null })
/** The user's named lists (`sender IN list:banks`). */
export const listNamedLists = () => call<NamedListDef[]>('list_named_lists')
/** Running Meshes in the order they run, with what each decides and what earlier ones take from it. */
export const meshOrder = (windowDays: number) => call<MeshOrder>('mesh_order', { windowDays })

export const listSignals = () => call<Signal[]>('list_signals')
export const signalVersions = (name: string) => call<Signal[]>('signal_versions', { name })
export const signalEvaluations = (digId: string, messageId: string) => call<SignalEvaluation[]>('signal_evaluations', { digId, messageId })

export const listStrata = () => call<Stratum[]>('list_strata')

export const listConversations = () => call<Conversation[]>('list_conversations')
/** What Riddle noticed about its rules: Finds that pile up on one subject, and senders that belong on a list. */
export const listSuggestions = () => call<Suggestions>('list_suggestions')
export const getConversation = (conversationId: string) => call<Conversation>('get_conversation', { conversationId })
export const directorSend = (args: { conversationId?: string | null; message: string; digIds?: string[] | null; title?: string | null }) =>
  call<DirectorSendResult>('director_send', { conversationId: args.conversationId ?? null, message: args.message, digIds: args.digIds ?? null, title: args.title ?? null })

export const directorRetry = (conversationId: string) => call<DirectorSendResult>('director_retry', { conversationId })

export const listExpeditions = () => call<Expedition[]>('list_expeditions')
export const getExpedition = (expeditionId: string) => call<Expedition>('get_expedition', { expeditionId })

/** Drafts, newest first; scheduled ones (the Outbox) are left out unless asked for. */
export const listDrafts = (digId?: string | null, includeScheduled = false) => call<Draft[]>('list_drafts', { digId: digId ?? null, includeScheduled })
export const getDraft = (digId: string, draftId: string) => call<Draft>('get_draft', { digId, draftId })
/** The Outbox: drafts with `sendAt` set, across accounts, soonest first. */
export const listScheduled = () => call<Draft[]>('list_scheduled')
/** The invitation in a message's `text/calendar` part, parsed in Rust; null when the message carries none. */
export const parseInvite = (digId: string, messageId: string) => call<Invite | null>('parse_invite', { digId, messageId })
/** To/Cc/Bcc suggestions over People, ranked in Rust; `digId` scopes to one account's correspondents. */
export const suggestRecipients = (q: string, digId?: string | null, limit = 8) => call<Recipient[]>('suggest_recipients', { q, digId: digId ?? null, limit })

export const getSettings = () => call<Settings>('get_settings')
export const getUserProfile = () => call<UserProfile>('get_user_profile')
export const privacyStatement = (digId?: string | null) => call<string>('privacy_statement', { digId: digId ?? null })

export const readTrace = (digId: string, traceId: string) => call<DecisionTrace>('read_trace', { digId, traceId })
export const recentTraces = (args: { digId?: string | null; limit?: number } = {}) =>
  call<DecisionTrace[]>('recent_traces', { digId: args.digId ?? null, limit: args.limit ?? null })
export const usageSummary = (sinceDays?: number) => call<UsageSummary>('usage_summary', { sinceDays: sinceDays ?? null })
export const trustStats = (args: { digId?: string | null; sinceDays?: number } = {}) =>
  call<TrustStats>('trust_stats', { digId: args.digId ?? null, sinceDays: args.sinceDays ?? null })
export const traceStats = (args: { digId?: string | null; sinceDays?: number } = {}) =>
  call<TraceStats>('trace_stats', { digId: args.digId ?? null, sinceDays: args.sinceDays ?? null })

export const devInfo = () => call<DevInfo>('dev_info')
export const devArmed = () => call<boolean>('dev_armed')
/** Each account's labels, named, with message and unread counts. */
export const listLabels = (digId?: string | null) => call<LabelSummary[]>('list_labels', { digId: digId ?? null })
export const mailPlaces = (digId?: string | null) => call<MailPlaces>('mail_places', { digId: digId ?? null })
/** Unread mail behind the rail's Priority, Inbox, Spoil and Contamination. */
export const unreadCounts = (digId?: string | null) => call<UnreadCounts>('unread_counts', { digId: digId ?? null })
/** Model comparison (Developer → Models). */
export const comparisonOverview = () => call<BenchOverview>('comparison_overview')
export const comparisonRows = (limit = 50) => call<BenchRow[]>('comparison_rows', { limit })
export const directorComparisons = (limit = 20) => call<DirectorComparison[]>('director_comparisons', { limit })
/** The dev build's Hold / Ask / Allow and how many mailbox changes wait. */
export const mailboxWrites = () => call<MailboxWritesState>('mailbox_writes')
export const probeJudge = () => call<ProbeResult>('probe_judge')
export const probeLlm = () => call<ProbeResult>('probe_llm')
export const testNotification = () => call<{ sent: boolean }>('test_notification')
export const probeProvider = (digId: string) => call<ProbeResult>('probe_provider', { digId })
export const readAppLogs = (args: { limit?: number; category?: string | null; level?: string | null; text?: string | null } = {}) =>
  call<LogLine[]>('read_app_logs', { limit: args.limit ?? null, category: args.category ?? null, level: args.level ?? null, text: args.text ?? null })
export const logCategories = () => call<string[]>('log_categories')
/** The redacted diagnostics bundle, a JSON object; the pane pretty-prints it for the clipboard. */
export const exportDiagnostics = () => call<DiagnosticsBundle>('export_diagnostics')
export const updatePreview = () => call<UpdatePreview | null>('update_preview')

// ---------------------------------------------------------------------------
// Query keys, so events and pages agree on what to invalidate.

export const qk = {
  summary: ['summary'] as const,
  taskCentre: ['task_centre'] as const,
  digs: ['digs'] as const,
  digGroups: ['dig_groups'] as const,
  messages: ['messages'] as const,
  /** Under `messages`, so every message Action's invalidation refreshes it too. */
  priorityInbox: ['messages', 'priority'] as const,
  message: (digId: string, messageId: string) => ['message', digId, messageId] as const,
  thread: (digId: string, threadId: string) => ['thread', digId, threadId] as const,
  explain: (digId: string, messageId: string) => ['explain', digId, messageId] as const,
  inlineImages: (digId: string, messageId: string) => ['inline_images', digId, messageId] as const,
  /** Where a fetched attachment's bytes are; the chips and Save all share it. */
  attachment: (digId: string, messageId: string, attachmentId: string) => ['attachment', digId, messageId, attachmentId] as const,
  search: (query: string, digId: string | null) => ['search', query, digId] as const,
  finds: ['finds'] as const,
  find: (id: string) => ['find', id] as const,
  activity: ['activity'] as const,
  meshes: ['meshes'] as const,
  /** Under `meshes`, so every Mesh Action's invalidation refreshes the order too. */
  meshOrder: (windowDays: number) => ['meshes', 'order', windowDays] as const,
  /** Under `meshes`, so installing a pack or saving a list refreshes Meshes, order and packs together. */
  packs: ['meshes', 'packs'] as const,
  /** Under `meshes` too: installing or declining a pack refreshes the offers. */
  packOffers: ['meshes', 'offers'] as const,
  ruleCheck: ['meshes', 'check'] as const,
  ruleSamples: (meshId: string) => ['meshes', 'samples', meshId] as const,
  namedLists: ['meshes', 'lists'] as const,
  mesh: (id: string, version: number | null) => ['mesh', id, version] as const,
  meshVersions: (id: string) => ['mesh_versions', id] as const,
  signals: ['signals'] as const,
  signalVersions: (name: string) => ['signal_versions', name] as const,
  signalEvaluations: (digId: string, messageId: string) => ['signal_evaluations', digId, messageId] as const,
  strata: ['strata'] as const,
  conversations: ['conversations'] as const,
  conversation: (id: string) => ['conversation', id] as const,
  suggestions: ['suggestions'] as const,
  expeditions: ['expeditions'] as const,
  expedition: (id: string) => ['expedition', id] as const,
  /** Every drafts list, for an Action that may touch any account's (a send, an undo). */
  allDrafts: ['drafts'] as const,
  drafts: (digId: string) => ['drafts', digId] as const,
  /** Under `drafts`, so a draft Action's invalidation refreshes the Outbox too. */
  scheduled: ['drafts', 'scheduled'] as const,
  draft: (digId: string, draftId: string) => ['draft', digId, draftId] as const,
  invite: (digId: string, messageId: string) => ['invite', digId, messageId] as const,
  recipients: (digId: string | null, q: string) => ['recipients', digId, q] as const,
  settings: ['settings'] as const,
  profile: ['profile'] as const,
  privacy: (digId: string | null) => ['privacy', digId] as const,
  trace: (digId: string, traceId: string) => ['trace', digId, traceId] as const,
  recentTraces: ['recent_traces'] as const,
  usage: ['usage'] as const,
  traceStats: ['trace_stats'] as const,
  trustStats: ['trust_stats'] as const,
  devInfo: ['dev_info'] as const,
  devArmed: ['dev_armed'] as const,
  mailboxWrites: ['mailbox_writes'] as const,
  labels: ['labels'] as const,
  /** Under `messages`, so every message Action's invalidation refreshes the column's counts too. */
  places: ['messages', 'places'] as const,
  /** Under `messages` too: the rail's unread counts move with every message Action. */
  unreadCounts: ['messages', 'unread_counts'] as const,
  comparison: ['comparison'] as const,
  logs: ['logs'] as const,
  logCategories: ['log_categories'] as const,
  actions: ['actions'] as const,
  pending: ['pending'] as const,
  updatePreview: ['update_preview'] as const,
}
