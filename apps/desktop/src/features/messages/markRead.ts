/**
 * Mark a message read once it has been open for a moment. The preview pane
 * and the message page both count as opening (DAILY_DRIVER_PLAN §3); a
 * held j/k lands on many rows in a second, so nothing is marked until the
 * row has held for the dwell the setting names (at once, 1 s, 3 s, never).
 * The timer is cancelled when the row changes or the view unmounts. A
 * message opened from Spoil or Contamination is never marked by this:
 * reading what Riddle hid is review, not reading. The Action is the same
 * `mark_read` the ⇧I key runs, silent and without Undo; the row's bold
 * drops in place (`useAction` patches `labels`) before any refetch.
 *
 * Reading the last unread message of a Know Find closes it
 * (`riddle_app::find_reading`). That one is not silent: something left the
 * Finds list without a key being pressed, so a toast names it, with Undo.
 */
import { useCallback, useEffect, useRef } from 'react'
import type { ActionOutcome } from '@/bindings/ActionOutcome'
import type { Disposition } from '@/bindings/Disposition'
import type { MarkReadAfter } from '@/bindings/MarkReadAfter'
import { useSettings } from '@/lib/queries'
import { toast } from '@/lib/stores'
import { useAction, useLastUndoable } from '@/lib/useAction'

export type { MarkReadAfter }

const MARK_READ_AFTER: readonly MarkReadAfter[] = ['never', 'at_once', '1s', '3s']

/**
 * `compose.markReadAfter` from a settings object, defensively: the field
 * landed in the `Settings` binding beside this work, so it is read through
 * a guard rather than the type (an older cached settings object has no
 * `compose`), and an unknown or absent value is the 1 s default.
 */
export function markReadAfterOf(settings: unknown): MarkReadAfter {
  if (settings && typeof settings === 'object') {
    const compose = (settings as { compose?: unknown }).compose
    if (compose && typeof compose === 'object') {
      const v = (compose as { markReadAfter?: unknown }).markReadAfter
      if (typeof v === 'string' && (MARK_READ_AFTER as readonly string[]).includes(v)) return v as MarkReadAfter
    }
  }
  return '1s'
}

/** The dwell in milliseconds, or null for never. */
export function dwellMs(after: MarkReadAfter): number | null {
  switch (after) {
    case 'never':
      return null
    case 'at_once':
      return 0
    case '1s':
      return 1000
    case '3s':
      return 3000
  }
}

/** Spoil and Contamination are review, not reading. */
export function isReviewDisposition(d: Disposition | null | undefined): boolean {
  return d?.kind === 'spoil' || d?.kind === 'contamination'
}

export interface OpenMessage {
  digId: string
  id: string
  labels: string[]
  /** What Riddle decided, as far as the view knows it; null for undecided. */
  disposition: Disposition | null
}

/**
 * Start the dwell for `target` once `ready` (the message body is this
 * row's, the verdict is known). `review` is the page saying it shows hidden
 * mail (Spoil, Contamination, the Shadow review), over and above the row's
 * own disposition.
 */
export function useMarkReadOnOpen(target: OpenMessage | null, ready: boolean, review = false): void {
  const settings = useSettings()
  const { run } = useAction()
  const findsDone = useFindsDoneToast()
  const delay = dwellMs(markReadAfterOf(settings.data))
  const unread = !!target && target.labels.includes('UNREAD')
  const hidden = !!target && isReviewDisposition(target.disposition)
  const digId = target?.digId ?? null
  const id = target?.id ?? null
  /**
   * The row whose open has been decided. One open is one decision: a row
   * marked unread by ⇧U while it is still on screen stays unread until it
   * is opened again, and a settings load or the refetch after the mark
   * (which may say UNREAD for a beat) neither restarts nor cancels the
   * dwell. Only a new row, or the row going away, does.
   */
  const opened = useRef<string | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => {
    const key = ready && id && digId ? `${digId}/${id}` : null
    if (key === opened.current) {
      // The same open; only the setting turning to never takes the dwell back.
      if (delay === null) cancelTimer(timer)
      return
    }
    opened.current = key
    cancelTimer(timer)
    if (!key || !id || !digId || review || delay === null || !unread || hidden) return
    timer.current = setTimeout(() => {
      timer.current = null
      // Silent both ways: a failure leaves the row bold, which is the truth, and says nothing.
      void run('mark_read', { digId, messageIds: [id] }, { digId, successToast: false, offerUndo: false, skipInvalidate: false, toastErrors: false })
        .then(findsDone)
        .catch(() => {})
    }, delay)
  }, [digId, id, ready, review, delay, unread, hidden, run, findsDone])
  // Leaving the view cancels a dwell still running.
  useEffect(() => () => cancelTimer(timer), [])
}

function cancelTimer(timer: { current: ReturnType<typeof setTimeout> | null }): void {
  if (timer.current !== null) clearTimeout(timer.current)
  timer.current = null
}

/** The Know Finds a `mark_read` closed, as its outcome names them. */
export function findsDoneOf(outcome: Pick<ActionOutcome, 'result'> | null | undefined): { id: string; title: string }[] {
  const v = outcome?.result && typeof outcome.result === 'object' ? (outcome.result as Record<string, unknown>).findsDone : undefined
  return Array.isArray(v) ? v.filter((f): f is { id: string; title: string } => !!f && typeof f.id === 'string' && typeof f.title === 'string') : []
}

/**
 * The toast for a read that closed Know Finds, with Undo (the mail unread
 * again, the Find open again) and `u` pointed at it. Nothing when the read
 * closed none.
 */
export function useFindsDoneToast(): (outcome: ActionOutcome | null) => void {
  const { run } = useAction()
  return useCallback(
    (outcome: ActionOutcome | null) => {
      const done = findsDoneOf(outcome)
      const activityId = outcome?.activityId
      if (!done.length || !activityId) return
      useLastUndoable.getState().set(activityId)
      const one = done.length === 1
      toast(one ? `Done: “${done[0].title}”` : `${done.length} Know Finds done`, {
        kind: 'success',
        body: one ? 'You read it, so it moved to Done. Marking it unread brings it back.' : 'You read them, so they moved to Done. Marking one unread brings it back.',
        action: {
          label: 'Undo',
          onClick: async () => {
            await run('undo_activity', { activityId }, { successToast: 'Undone' })
            if (useLastUndoable.getState().lastActivityId === activityId) useLastUndoable.getState().set(null)
          },
        },
      })
    },
    [run],
  )
}
