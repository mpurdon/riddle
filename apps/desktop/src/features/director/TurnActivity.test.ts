/**
 * Undo this turn: newest first, skipping what is already undone, stopping
 * at the first row that cannot be undone or that the Action layer refuses.
 */
import { describe, expect, it } from 'vitest'
import type { Activity } from '@/bindings/Activity'
import type { Turn } from '@/bindings/Turn'
import { rowsForTurn, undoTurn } from './TurnActivity'

const row = (id: string, createdAt: string, undo: Activity['undo'], extra: Partial<Activity> = {}): Activity => ({
  id,
  actor: 'director',
  action: 'mark_read',
  summary: id,
  why: null,
  inputs: {},
  affected: [],
  result: { status: 'ok' },
  provenance: null,
  undo,
  digId: null,
  traceId: null,
  undoes: null,
  conversationId: 'conv_1',
  createdAt,
  ...extra,
})
const undoable: Activity['undo'] = { state: 'undoable', restore: {}, label: 'Undo' }

describe('undo this turn', () => {
  it('undoes newest first and stops at the first row that cannot be undone', async () => {
    const rows = [row('old', '2026-11-02T10:00:00Z', undoable), row('sent', '2026-11-02T10:01:00Z', { state: 'not_undoable', reason: 'sent mail cannot be unsent' }), row('newest', '2026-11-02T10:02:00Z', undoable), row('done', '2026-11-02T10:03:00Z', { state: 'undone', at: '2026-11-02T10:04:00Z', by: 'user', undo_activity_id: 'x' })]
    const calls: string[] = []
    const r = await undoTurn(rows, async (id) => void calls.push(id))
    expect(calls).toEqual(['newest'])
    expect(r.undone).toBe(1)
    expect(r.stoppedAt?.row.id).toBe('sent')
    expect(r.stoppedAt?.reason).toBe('sent mail cannot be unsent')
  })

  it('stops at an undo the Action layer refuses and reports how many went', async () => {
    const rows = [row('a', '2026-11-02T10:00:00Z', undoable), row('b', '2026-11-02T10:01:00Z', undoable), row('c', '2026-11-02T10:02:00Z', undoable)]
    const r = await undoTurn(rows, async (id) => {
      if (id === 'b') throw { kind: 'conflict', message: 'already undone', detail: null }
    })
    expect(r.undone).toBe(1)
    expect(r.stoppedAt?.row.id).toBe('b')
    expect(r.stoppedAt?.reason).toBe('already undone')
  })

  it('ties rows to a turn by its tool calls and by the window between the messages around it', () => {
    const turns: Turn[] = [
      { role: 'user', content: 'first', toolCalls: [], createdAt: '2026-11-02T09:00:00Z', inputTokens: 0n, outputTokens: 0n, costUsd: null },
      { role: 'director', content: 'did one', toolCalls: [{ id: 'tc1', action: 'mark_read', args: {}, input: {}, ok: true, summary: '', activityId: 'by_tool', latencyMs: 1n, untrusted: false }], createdAt: '2026-11-02T09:01:00Z', inputTokens: 0n, outputTokens: 0n, costUsd: null },
      { role: 'user', content: 'second', toolCalls: [], createdAt: '2026-11-02T09:10:00Z', inputTokens: 0n, outputTokens: 0n, costUsd: null },
      { role: 'director', content: 'did two', toolCalls: [], createdAt: '2026-11-02T09:11:00Z', inputTokens: 0n, outputTokens: 0n, costUsd: null },
    ]
    const activity = [
      row('by_tool', '2026-11-02T09:00:30Z', undoable, { conversationId: undefined }),
      row('in_first_window', '2026-11-02T09:00:40Z', undoable),
      row('in_second_window', '2026-11-02T09:10:30Z', undoable),
      row('other_conversation', '2026-11-02T09:10:31Z', undoable, { conversationId: 'conv_2' }),
      row('its_undo', '2026-11-02T09:10:32Z', undoable, { action: 'undo_activity' }),
    ]
    expect(rowsForTurn(turns, 1, activity, 'conv_1').map((a) => a.id)).toEqual(['in_first_window', 'by_tool'])
    expect(rowsForTurn(turns, 3, activity, 'conv_1').map((a) => a.id)).toEqual(['in_second_window'])
    expect(rowsForTurn(turns, 0, activity, 'conv_1')).toEqual([])
  })
})
