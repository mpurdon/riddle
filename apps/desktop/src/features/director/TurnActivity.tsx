/**
 * One Director turn's Activity rows, under the turn (docs/DAILY_DRIVER_PLAN.md
 * §11, "One turn, one Undo"): each row with its own Undo, and "Undo this
 * turn", which undoes them newest first and stops at the first that cannot
 * be undone (a send that went). The rows are matched to the turn by the
 * Activity ids its tool calls recorded, and, for rows the record ties to
 * the conversation without a tool call (an Action the Director ran through
 * a plan), by falling between the person's message (or a notice from
 * Riddle, which starts a repair turn) and the next one.
 */
import { Undo2 } from 'lucide-react'
import type { Activity } from '@/bindings/Activity'
import type { Turn } from '@/bindings/Turn'
import { cx, fmtTime } from '@/lib/format'
import { useAction } from '@/lib/useAction'
import { Button } from '@/components/ui/Button'
import { Chip } from '@/components/ui/Chip'

/** The Activity rows of the Director turn at `index`, newest first. */
export function rowsForTurn(turns: Turn[], index: number, activity: Activity[], conversationId: string): Activity[] {
  const turn = turns[index]
  if (!turn || turn.role === 'user' || turn.role === 'notice') return []
  const ids = new Set(turn.toolCalls.map((c) => c.activityId).filter((id): id is string => !!id))
  let start: string | null = null
  for (let i = index - 1; i >= 0; i -= 1) {
    if (turns[i].role === 'user' || turns[i].role === 'notice') {
      start = turns[i].createdAt
      break
    }
  }
  let end: string | null = null
  for (let i = index + 1; i < turns.length; i += 1) {
    if (turns[i].role === 'user' || turns[i].role === 'notice') {
      end = turns[i].createdAt
      break
    }
  }
  const inWindow = (a: Activity) => a.conversationId === conversationId && (start === null || a.createdAt >= start) && (end === null || a.createdAt < end)
  return activity
    .filter((a) => a.action !== 'undo_activity' && (ids.has(a.id) || inWindow(a)))
    .sort((a, b) => b.createdAt.localeCompare(a.createdAt))
}

export interface UndoTurnResult {
  undone: number
  /** The row the run stopped at, with why; null when every row was undone or skipped. */
  stoppedAt: { row: Activity; reason: string } | null
}

/**
 * Undo the rows newest first. An already undone row is skipped; one that
 * cannot be undone stops the run, as does an undo the Action layer refuses.
 */
export async function undoTurn(rows: Activity[], undo: (activityId: string) => Promise<unknown>): Promise<UndoTurnResult> {
  const ordered = [...rows].sort((a, b) => b.createdAt.localeCompare(a.createdAt))
  let undone = 0
  for (const row of ordered) {
    if (row.undo.state === 'undone') continue
    if (row.undo.state === 'not_undoable') return { undone, stoppedAt: { row, reason: row.undo.reason } }
    try {
      await undo(row.id)
      undone += 1
    } catch (e) {
      return { undone, stoppedAt: { row, reason: e instanceof Error ? e.message : typeof e === 'object' && e && 'message' in e ? String((e as { message: unknown }).message) : 'the undo was refused' } }
    }
  }
  return { undone, stoppedAt: null }
}

export function TurnActivity({ rows, onUndoTurn, busy }: { rows: Activity[]; onUndoTurn: () => void; busy: boolean }) {
  const { run } = useAction()
  if (!rows.length) return null
  const undoable = rows.filter((r) => r.undo.state === 'undoable')
  return (
    <div className="mt-2 border-t border-line pt-2" aria-label="What this turn did">
      <div className="mb-1 flex items-center gap-2 text-2xs font-semibold uppercase tracking-wide text-clay">
        What this turn did ({rows.length})
        {undoable.length ? (
          <Button size="sm" variant="secondary" icon={<Undo2 />} busy={busy} busyLabel="Undoing…" className="ml-auto normal-case tracking-normal" onClick={onUndoTurn} title="Undo everything this turn did, newest first; stops at the first that cannot be undone (a sent message)">
            Undo this turn{undoable.length > 1 ? ` (${undoable.length})` : ''}
          </Button>
        ) : null}
      </div>
      <ul className="flex flex-col gap-1">
        {rows.map((a) => {
          const undone = a.undo.state === 'undone'
          return (
            <li key={a.id} className={cx('flex items-center gap-2 rounded border border-line bg-paper px-2 py-1 text-xs', undone && 'text-ink-2')}>
              <span className="w-12 shrink-0 text-clay">{fmtTime(a.createdAt)}</span>
              <span className={cx('min-w-0 flex-1 truncate', undone && 'line-through decoration-clay')} title={a.summary}>
                {a.summary}
              </span>
              {undone ? <Chip tone="neutral">Undone</Chip> : null}
              {a.undo.state === 'not_undoable' ? <span className="text-clay" title={a.undo.reason}>cannot undo</span> : null}
              {a.undo.state === 'undoable' ? (
                <Button size="sm" variant="ghost" icon={<Undo2 />} disabledReason={busy ? 'Undo this turn is running' : null} onClick={() => void run('undo_activity', { activityId: a.id }, { successToast: 'Undone' })} title={a.undo.label}>
                  Undo
                </Button>
              ) : null}
            </li>
          )
        })}
      </ul>
    </div>
  )
}
