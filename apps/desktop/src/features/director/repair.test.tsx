/**
 * The person's side of a repaired proposal (`riddle_agent::repair`): a toast
 * at each step that opens the conversation, the replacement card marked New
 * with what it replaces, and the notice in the conversation set apart from
 * both the person's words and the Director's.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, screen, within } from '@testing-library/react'
import { QueryClient } from '@tanstack/react-query'
import type { PendingAction } from '@/bindings/PendingAction'
import { qk } from '@/lib/api'
import { handleEvent } from '@/lib/events'
import { u64 } from '@/lib/format'
import { repairToast } from '@/lib/repair'
import { useToasts } from '@/lib/stores'
import { mountApp } from '@/test/mountApp'

afterEach(() => {
  cleanup()
  useToasts.setState({ toasts: [] })
})

describe('the repair toast', () => {
  it('says the proposal failed and the Director is on it, then that a new one is ready', () => {
    expect(repairToast('Save list banks', { stage: 'started' })).toEqual({
      title: '“Save list banks” failed to apply',
      body: 'The Director is working on a corrected proposal.',
      kind: 'warn',
    })
    expect(repairToast('Save list banks', { stage: 'proposed', count: 1 })).toEqual({
      title: 'The Director has a new proposal',
      body: 'It replaces “Save list banks”, which failed. It is marked New in Proposals.',
      kind: 'success',
    })
    expect(repairToast('Save list banks', { stage: 'proposed', count: 2 }).title).toBe('The Director has 2 new proposals')
    expect(repairToast('Save list banks', { stage: 'no_fix' }).body).toBe('It says why in the conversation.')
    expect(repairToast('Save list banks', { stage: 'needs_you', reason: 'the corrected proposal failed too' })).toEqual({
      title: '“Save list banks” needs you',
      body: 'The Director did not fix it: the corrected proposal failed too.',
      kind: 'error',
    })
  })

  it('arrives with the event, refreshes Proposals and the conversation, and Open goes to the conversation', () => {
    const qc = new QueryClient()
    const spy = vi.spyOn(qc, 'invalidateQueries').mockResolvedValue()
    handleEvent(qc, { type: 'director_repair', conversation_id: 'conv_lists', summary: 'Save list banks', stage: { stage: 'started' } })
    const keys = spy.mock.calls.map((c) => JSON.stringify(c[0]?.queryKey))
    expect(keys).toContain(JSON.stringify(qk.pending))
    expect(keys).toContain(JSON.stringify(qk.conversation('conv_lists')))
    const [t] = useToasts.getState().toasts
    expect(t.title).toBe('“Save list banks” failed to apply')
    expect(t.action?.label).toBe('Open')
    void t.action?.onClick()
    expect(window.location.hash).toBe('#/director/conv_lists')
  })
})

describe('a repaired proposal and its notice', () => {
  it('marks the replacement New and names the proposal it replaces and how that one failed', async () => {
    mountApp('#/director/conv_morning', (s) => {
      const p: PendingAction = {
        id: 'pend_fixed',
        action: 'save_list',
        args: { name: 'banks', entries: ['bank.example'] },
        realArguments: { name: 'banks', entries: ['bank.example'] },
        summary: 'Save list banks (1 entry)',
        confirmation: 'approval',
        reason: 'save_list is at suggest for this Dig',
        principal: { kind: 'director', conversation_id: 'conv_morning', read_untrusted: false },
        createdAt: new Date().toISOString(),
        revises: { pendingId: 'pend_broken', summary: 'Save list', error: 'missing argument name' },
      }
      s.pending.set(p.id, p)
    })
    const panel = await screen.findByRole('region', { name: 'Proposals' })
    // The summary shows twice on a card whose change line falls back to it.
    const li = (await within(panel).findAllByText('Save list banks (1 entry)'))[0].closest('li')!
    const note = within(li).getByRole('note')
    expect(within(note).getByText('New')).toBeTruthy()
    expect(note.textContent).toContain('Replaces “Save list”, which failed: missing argument name')
  })

  it('shows the notice as Riddle’s, with what failed first and the arguments after', async () => {
    mountApp('#/director/conv_morning', (s) => {
      const conv = s.conversations.find((c) => c.id === 'conv_morning')!
      conv.turns.push({
        role: 'notice',
        content: 'Applying “Save list” failed: missing argument name\nThe proposal was save_list with {}. It is no longer in Proposals; the Director is working on a corrected one.',
        toolCalls: [],
        createdAt: new Date().toISOString(),
        inputTokens: u64(0),
        outputTokens: u64(0),
        costUsd: null,
      })
    })
    const notice = await screen.findByRole('note', { name: 'Notice from Riddle' })
    expect(within(notice).getByText('Applying “Save list” failed: missing argument name')).toBeTruthy()
    expect(notice.textContent).toContain('The proposal was save_list with {}.')
  })
})
