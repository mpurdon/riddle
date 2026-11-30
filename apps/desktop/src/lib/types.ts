/**
 * Spec-only shapes from docs/COMMANDS.md. These mirror the shapes the
 * backend will expose until a ts-rs binding exists; when one lands in
 * `src/bindings/`, the import here is swapped and nothing else moves.
 */
import type { BuildStamp } from '@/bindings/BuildStamp'
import type { FindType } from '@/bindings/FindType'
import type { ServiceHealth } from '@/bindings/ServiceHealth'
import type { SimulationReport } from '@/bindings/SimulationReport'
import type { TaskCentre } from '@/bindings/TaskCentre'

export type DispositionFilter = 'find' | 'filed' | 'spoil' | 'contamination' | 'unresolved'

export interface MessageFilter {
  disposition?: DispositionFilter
  findType?: FindType
  label?: string
  query?: string
  from?: string
  threadId?: string
  since?: string
  until?: string
  stratum?: string
  unclassifiedOnly?: boolean
  /** The Shadow review list: only messages with a proposal, shown as the proposal. */
  shadowOnly?: boolean
  /** false hides mail a newer one of its `+ Replaces` series superseded; true lists only that. */
  superseded?: boolean
  /** A place in the mail column (`label:Receipts`, `topic:Receipts`, `mailbox:INBOX`). */
  place?: string
}

export type { LogLevel as LogLevelSetting } from '@/bindings/LogLevel'
export type { JudgeSettings } from '@/bindings/JudgeSettings'
export type { LlmSettings } from '@/bindings/LlmSettings'
export type { NotificationMode } from '@/bindings/NotificationMode'
export type { NotificationSettings } from '@/bindings/NotificationSettings'
export type { Settings } from '@/bindings/Settings'

export interface SignalTestSample {
  messageId: string
  digId: string
  expected?: string
  got: string
  confidence: number
}

export interface SignalTestReport {
  name: string
  version: number
  sampleSize: number
  agreement: number
  falsePositives: number
  falseNegatives: number
  uncertain: number
  latencyMs: number
  costUsd: number | null
  distribution: Record<string, number>
  samples: SignalTestSample[]
}

export interface TraceStats {
  count: number
  escalated: number
  unresolved: number
  avgTotalMs: number
  avgJudgeMs: number
  judgeTokens: number
  judgeCostUsd: number | null
  llmCostUsd: number | null
}

export interface UpdatePreview {
  fromVersion: string
  toVersion: string
  changedSignals: number
  changedMeshes: number
  report: SimulationReport
}

export interface StoreInfo {
  label: string
  path: string
  sizeBytes: number
}

/** One row of the swallowed-failure table: a bookkeeping site that logged and dropped a failure. */
export interface SwallowedFailure {
  category: string
  site: string
  count: number
  lastAt: string
  lastError: string
}

export interface DevInfo {
  build: BuildStamp
  dev: boolean
  os: string
  arch: string
  uptimeSeconds: number
  dataDir: string
  logDir: string
  /** The log file being written now, which the Logs pane tails after a restart. */
  logFile?: string
  configDir: string
  cacheDir: string
  stores: StoreInfo[]
  storeFault: string | null
  logLevel: string
  swallowed: SwallowedFailure[]
}

export interface LogLine {
  at: string
  level: string
  category: string
  message: string
  payload: unknown | null
}

export interface ProbeResult {
  ok: boolean
  latencyMs: number
  message: string
  /** The judge and LLM probes add the client's health after the call. */
  health?: ServiceHealth | null
  /** The judge probe: no key where the settings look, a setup to finish rather than a failure. */
  notSetUp?: boolean
}

/** The redacted diagnostics bundle (`export_diagnostics`): one JSON document for an issue. */
export interface DiagnosticsBundle {
  exportedAt: string
  redaction: string
  runtime: DevInfo
  taskCentre: TaskCentre
  traceStats: TraceStats
  judge: { identity: unknown; health: ServiceHealth } | null
  llm: { identity: unknown; health: ServiceHealth } | null
  digs: unknown[]
  actions: number
  settings: unknown
  swallowed: SwallowedFailure[]
  warnings: LogLine[]
}

export interface DirectorSendResult {
  conversationId: string
}

/** The line information `parse_mesh` returns in the detail of an `invalid` error. */
export interface MeshParseIssue {
  line: number
  column?: number
  message: string
}

/** The invite card's data, parsed in Rust (`parse_invite`); `allDay` means the event was given as dates, so the card shows the day and no hour. */
export type { Invite } from '@/bindings/Invite'
