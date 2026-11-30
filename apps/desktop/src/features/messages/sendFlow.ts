/**
 * What happens after Send (docs/DAILY_DRIVER_PLAN.md §8). A send with the
 * delay on comes back scheduled: the composer has closed, and the toast
 * counts the delay down with Undo beside it. Undo runs `undo_activity`,
 * which is `cancel_send` while the draft waits, and reopens the composer
 * on the draft. When the time comes the toast says "Sending…" (or how much
 * it is uploading, over 5 MB) and watches the Outbox: the draft leaves it
 * when the job has sent, and the toast becomes "Sent". A send for a later
 * time keeps a plain toast with Undo. A send that went at once says "Sent".
 */
import type { QueryClient } from '@tanstack/react-query'
import type { ActionOutcome } from '@/bindings/ActionOutcome'
import { getDraft, listScheduled, qk } from '@/lib/api'
import { fmtBytes } from '@/lib/format'
import { log } from '@/lib/ipc'
import { PROGRESS_FROM_BYTES, scheduledTitle } from '@/lib/outgoing'
import { toast, useComposer, useToasts } from '@/lib/stores'
import { useLastUndoable, type RunOptions } from '@/lib/useAction'

export interface ScheduledSend {
  scheduled: true
  sendAt: string
  draftId: string
  jobId: string
}

export function isScheduledSend(r: unknown): r is ScheduledSend {
  return !!r && typeof r === 'object' && (r as ScheduledSend).scheduled === true && typeof (r as ScheduledSend).sendAt === 'string'
}

/** A scheduled send within this many ms of now is the undo-send delay: the toast counts it down and then reports the send. */
const COUNTDOWN_MAX_MS = 90_000
/** How long the toast watches the Outbox for the draft to leave before giving up on "Sent". */
const WATCH_MAX_MS = 60_000

type Run = <T = unknown>(action: string, args?: Record<string, unknown>, opts?: RunOptions) => Promise<(ActionOutcome & { result: T }) | null>

export interface AnnounceSend {
  outcome: ActionOutcome
  digId: string
  draftId: string
  /** The attachments' total, for the upload line. */
  totalBytes: number
  run: Run
  qc: QueryClient
}

/** The toast for a send that has just been accepted; returns the toast id. */
export function announceSend({ outcome, digId, draftId, totalBytes, run, qc }: AnnounceSend): number {
  const r = outcome.result
  if (!isScheduledSend(r)) return toast('Sent', { kind: 'success' })
  const sendAt = r.sendAt
  const activityId = outcome.activityId
  if (activityId) useLastUndoable.getState().set(activityId)
  const left = new Date(sendAt).getTime() - Date.now()
  const countdown = left <= COUNTDOWN_MAX_MS
  const undo = activityId
    ? {
        label: 'Undo',
        onClick: async () => {
          const out = await run('undo_activity', { activityId }, { successToast: 'Send cancelled; the draft is open again' })
          if (useLastUndoable.getState().lastActivityId === activityId) useLastUndoable.getState().set(null)
          if (!out) return
          try {
            const draft = await getDraft(digId, draftId)
            useComposer.getState().show({ digId, draft, mode: 'edit' })
          } catch (e) {
            log('warn', 'ui', `draft did not reopen after undo: ${String((e as Error)?.message ?? e)}`)
          }
        },
      }
    : undefined
  const id = toast(scheduledTitle(sendAt), { kind: 'success', action: undo, ttlMs: countdown ? left + 12_000 : 8_000 })
  if (!countdown) return id
  const update = useToasts.getState().update
  const showing = () => useToasts.getState().toasts.some((t) => t.id === id)
  const tick = setInterval(() => {
    if (!showing()) {
      clearInterval(tick)
      return
    }
    if (new Date(sendAt).getTime() - Date.now() > 500) update(id, { title: scheduledTitle(sendAt), ttlMs: new Date(sendAt).getTime() - Date.now() + 12_000 })
    else {
      clearInterval(tick)
      update(id, { title: totalBytes > PROGRESS_FROM_BYTES ? `Uploading ${fmtBytes(totalBytes)}…` : 'Sending…', action: null, ttlMs: WATCH_MAX_MS })
      void watchSent(id, draftId, qc)
    }
  }, 1000)
  return id
}

/** Poll the Outbox until the draft has left it (the job sent), then say so. */
async function watchSent(toastId: number, draftId: string, qc: QueryClient): Promise<void> {
  const started = Date.now()
  const update = useToasts.getState().update
  while (Date.now() - started < WATCH_MAX_MS) {
    if (!useToasts.getState().toasts.some((t) => t.id === toastId)) return
    try {
      const waiting = await listScheduled()
      if (!waiting.some((d) => d.id === draftId)) {
        update(toastId, { title: 'Sent', ttlMs: 4000 })
        void qc.invalidateQueries({ queryKey: qk.scheduled })
        void qc.invalidateQueries({ queryKey: qk.messages })
        void qc.invalidateQueries({ queryKey: qk.activity })
        return
      }
    } catch (e) {
      log('warn', 'ui', `outbox watch failed: ${String((e as Error)?.message ?? e)}`)
    }
    await new Promise((r) => setTimeout(r, 1000))
  }
  update(toastId, { title: 'Still sending; the Outbox shows it', ttlMs: 6000 })
}
