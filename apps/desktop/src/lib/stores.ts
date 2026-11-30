/**
 * Client-side stores. Everything durable lives in the Rust core; these hold
 * only what the webview needs between renders: toasts, banners, the Dig
 * filter, the Director's streaming state, the composer and the confirmation
 * queue. Pending proposals are a query (`usePending`), not a store.
 */
import { create } from 'zustand'
import type { PendingAction } from '@/bindings/PendingAction'
import type { ToolCall } from '@/bindings/ToolCall'
import type { Draft } from '@/bindings/Draft'
import type { RiddleEvent } from '@/bindings/RiddleEvent'

// ---------------------------------------------------------------------------
// Toasts: fleeting acknowledgements, and the in-place confirmation tier.

export interface Toast {
  id: number
  title: string
  body?: string
  kind: 'info' | 'success' | 'warn' | 'error'
  /** A single affordance, e.g. Undo. */
  action?: { label: string; onClick: () => void | Promise<void> }
  ttlMs: number
  createdAt: number
}

interface ToastState {
  toasts: Toast[]
  push: (t: Omit<Toast, 'id' | 'createdAt' | 'ttlMs'> & { ttlMs?: number }) => number
  /**
   * Change a toast that is still showing: "Sending in 10 s · Undo" becomes
   * "Sent" once the delay has run, with its Undo gone and a fresh ttl. A
   * toast already dismissed is left alone.
   */
  update: (id: number, patch: Partial<Omit<Toast, 'id' | 'createdAt' | 'action'>> & { action?: Toast['action'] | null }) => void
  dismiss: (id: number) => void
}

let toastSeq = 0
export const useToasts = create<ToastState>((set) => ({
  toasts: [],
  push: (t) => {
    const id = ++toastSeq
    const toast: Toast = { ...t, id, createdAt: Date.now(), ttlMs: t.ttlMs ?? (t.action ? 8000 : 4000) }
    set((s) => ({ toasts: [...s.toasts.slice(-4), toast] }))
    return id
  },
  update: (id, patch) =>
    set((s) => ({
      toasts: s.toasts.map((x) => {
        if (x.id !== id) return x
        const { action, ...rest } = patch
        const next: Toast = { ...x, ...rest, createdAt: Date.now() }
        if (action === null) delete next.action
        else if (action) next.action = action
        return next
      }),
    })),
  dismiss: (id) => set((s) => ({ toasts: s.toasts.filter((x) => x.id !== id) })),
}))

export function toast(title: string, opts: Partial<Omit<Toast, 'id' | 'createdAt' | 'title'>> = {}): number {
  return useToasts.getState().push({ title, kind: opts.kind ?? 'info', ...opts })
}

// ---------------------------------------------------------------------------
// Banners: persistent, until the condition clears.

interface BannerState {
  storeFault: string | null
  updateAvailable: string | null
  setStoreFault: (m: string | null) => void
  setUpdateAvailable: (v: string | null) => void
}

export const useBanners = create<BannerState>((set) => ({
  storeFault: null,
  updateAvailable: null,
  setStoreFault: (storeFault) => set({ storeFault }),
  setUpdateAvailable: (updateAvailable) => set({ updateAvailable }),
}))

// ---------------------------------------------------------------------------
// UI: the Dig filter, dev flag, help sheet.

interface UiState {
  digId: string | null
  setDigId: (id: string | null) => void
  helpOpen: boolean
  setHelpOpen: (v: boolean) => void
  taskCentreOpen: boolean
  setTaskCentreOpen: (v: boolean) => void
  /** Developer overlay chips on Finds and messages (§83). */
  devOverlay: boolean
  setDevOverlay: (v: boolean) => void
}

export const useUi = create<UiState>((set) => ({
  digId: null,
  setDigId: (digId) => set({ digId }),
  helpOpen: false,
  setHelpOpen: (helpOpen) => set({ helpOpen }),
  taskCentreOpen: false,
  setTaskCentreOpen: (taskCentreOpen) => set({ taskCentreOpen }),
  devOverlay: false,
  setDevOverlay: (devOverlay) => set({ devOverlay }),
}))

// ---------------------------------------------------------------------------
// Director: streaming deltas and tool calls per conversation, until done.

export interface LiveTurn {
  text: string
  toolCalls: ToolCall[]
  done: boolean
  error: string | null
  startedAt: number
}

interface DirectorState {
  live: Record<string, LiveTurn>
  /**
   * A draft for the composer from "Talk to the Director" or the search box.
   * The page shows it and focuses it; it is never sent until the person presses Enter.
   */
  prefill: string | null
  /** What the prefilled draft is about ("The Stack · Runtime…"): the new conversation's title. */
  prefillTitle: string | null
  setPrefill: (p: string | null, title?: string | null) => void
  begin: (conversationId: string) => void
  delta: (conversationId: string, text: string) => void
  toolCall: (conversationId: string, call: ToolCall) => void
  done: (conversationId: string, error: string | null) => void
  clear: (conversationId: string) => void
}

export const useDirector = create<DirectorState>((set) => ({
  live: {},
  prefill: null,
  prefillTitle: null,
  setPrefill: (prefill, title = null) => set({ prefill, prefillTitle: title }),
  begin: (id) => set((s) => ({ live: { ...s.live, [id]: { text: '', toolCalls: [], done: false, error: null, startedAt: Date.now() } } })),
  delta: (id, text) =>
    set((s) => {
      const cur = s.live[id] ?? { text: '', toolCalls: [], done: false, error: null, startedAt: Date.now() }
      return { live: { ...s.live, [id]: { ...cur, text: cur.text + text } } }
    }),
  toolCall: (id, call) =>
    set((s) => {
      const cur = s.live[id] ?? { text: '', toolCalls: [], done: false, error: null, startedAt: Date.now() }
      return { live: { ...s.live, [id]: { ...cur, toolCalls: [...cur.toolCalls, call] } } }
    }),
  done: (id, error) =>
    set((s) => {
      const cur = s.live[id]
      if (!cur) return s
      return { live: { ...s.live, [id]: { ...cur, done: true, error } } }
    }),
  clear: (id) =>
    set((s) => {
      const next = { ...s.live }
      delete next[id]
      return { live: next }
    }),
}))

// Proposals have no store: `usePending()` (list_pending) is the one source of
// truth, so a proposal survives a restart and the rail badge, the Director
// page and the Action layer agree. `proposal_created` only invalidates it.

// ---------------------------------------------------------------------------
// Composer: one draft open at a time, as a slide-over.

export interface ComposerOpen {
  digId: string
  /** `id` is '' until the first save creates the draft (a new message); a reply is created on open so its quote arrives at once. */
  draft: Draft
  mode: 'new' | 'reply' | 'forward' | 'edit'
  /**
   * Edit from a Director send card: the proposal stays pending and the
   * composer's own Send confirms it instead of invoking a new send.
   */
  pending?: PendingAction | null
  /** Shown in the full content area (the `/compose/:digId/:draftId` route) rather than as the slide-over. */
  popped?: boolean
}

interface ComposerState {
  open: ComposerOpen | null
  show: (c: ComposerOpen) => void
  /** The slide-over and the popped-out page share the one open draft; this flips which shows it. */
  setPopped: (popped: boolean) => void
  close: () => void
}

export const useComposer = create<ComposerState>((set) => ({
  open: null,
  show: (open) => set({ open }),
  setPopped: (popped) => set((s) => (s.open ? { open: { ...s.open, popped } } : s)),
  close: () => set({ open: null }),
}))

// ---------------------------------------------------------------------------
// Confirmation queue: a PendingAction waiting on a real control (§51).

export interface ConfirmRequest {
  id: number
  pending: PendingAction
  resolve: (confirmed: boolean) => void
}

interface ConfirmState {
  queue: ConfirmRequest[]
  ask: (pending: PendingAction) => Promise<boolean>
  settle: (id: number, confirmed: boolean) => void
}

let confirmSeq = 0
export const useConfirmQueue = create<ConfirmState>((set) => ({
  queue: [],
  ask: (pending) =>
    new Promise<boolean>((resolve) => {
      const id = ++confirmSeq
      set((s) => ({ queue: [...s.queue, { id, pending, resolve }] }))
    }),
  settle: (id, confirmed) =>
    set((s) => {
      const req = s.queue.find((r) => r.id === id)
      req?.resolve(confirmed)
      return { queue: s.queue.filter((r) => r.id !== id) }
    }),
}))

// ---------------------------------------------------------------------------
// Live pipeline: PipelineStage events, kept briefly for the Developer views.

export interface PipelineEntry {
  at: number
  messageId: string
  /** The Sift pass the stage belongs to, as the trace and the log lines name it. */
  passId: string
  stage: string
  ms: number
}

interface PipelineState {
  entries: PipelineEntry[]
  push: (e: PipelineEntry) => void
  clear: () => void
}

export const usePipeline = create<PipelineState>((set) => ({
  entries: [],
  push: (e) => set((s) => ({ entries: [...s.entries.slice(-199), e] })),
  clear: () => set({ entries: [] }),
}))

// ---------------------------------------------------------------------------
// Recent events, for the Activity Timeline and the Developer overlay.

export interface SeenEvent {
  at: number
  event: RiddleEvent
}

interface EventLogState {
  events: SeenEvent[]
  push: (e: RiddleEvent) => void
}

export const useEventLog = create<EventLogState>((set) => ({
  events: [],
  push: (event) => set((s) => ({ events: [...s.events.slice(-299), { at: Date.now(), event }] })),
}))
