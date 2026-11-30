/**
 * The send card and Apply all against the mocks: the card shows the real
 * recipients and the reason, `1` confirms through the approval dialog, `3`
 * declines and deletes a draft the Director wrote, Edit hands the draft to
 * the composer with the proposal still pending, and Apply all stops at
 * the first failure.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import type { Activity } from '@/bindings/Activity'
import type { PendingAction } from '@/bindings/PendingAction'
import { assembleDraft } from '@/lib/mocks/compose'
import type { MockState } from '@/lib/mocks/state'
import { useComposer } from '@/lib/stores'
import { mountApp } from '@/test/mountApp'

afterEach(() => {
  cleanup()
  useComposer.getState().close()
})

/** A Director draft, its Activity row, and the pending send for it; `byUser` makes it a draft the person started. */
function seedSend(state: MockState, opts: { byUser?: boolean; id?: string; draftId?: string } = {}): PendingAction {
  state.writes = 'allow'
  const subject = opts.draftId ? `Re: Jeep brakes (${opts.draftId})` : 'Re: Jeep brakes'
  const draft = assembleDraft(state, 'dig_personal', { threadId: 't_pers_jeep', inReplyTo: 'm_pers_adam_3', to: [{ email: 'adam.k@mechanics.example', name: 'Adam Kowalski' }], subject, bodyText: 'Hi Adam,\n\nOption A please.' }, null)
  if (opts.draftId) draft.id = opts.draftId
  state.drafts.push(draft)
  const activity: Activity = {
    id: `act_${draft.id}`,
    actor: opts.byUser ? 'user' : 'director',
    action: 'create_draft',
    summary: 'created a draft',
    why: null,
    inputs: {},
    affected: [{ kind: 'draft', id: draft.id }],
    result: { status: 'ok' },
    provenance: null,
    undo: { state: 'not_undoable', reason: 'x' },
    digId: 'dig_personal',
    traceId: null,
    undoes: null,
    conversationId: 'conv_morning',
    createdAt: new Date().toISOString(),
  }
  state.activity.unshift(activity)
  const p: PendingAction = {
    id: opts.id ?? `pend_send_${draft.id}`,
    action: 'send_message',
    args: { digId: 'dig_personal', draftId: draft.id },
    realArguments: { digId: 'dig_personal', draftId: draft.id, from: 'matt.purdon@gmail.example', to: draft.to, cc: [], bcc: [], subject: draft.subject, replyTo: draft.inReplyTo },
    summary: `Send "${draft.subject}" to Adam Kowalski`,
    confirmation: 'approval',
    reason: 'The Director read mail in this task, so sending needs your approval',
    principal: { kind: 'director', conversation_id: 'conv_morning', read_untrusted: true },
    createdAt: new Date().toISOString(),
  }
  state.pending.set(p.id, p)
  return p
}

async function card(summary: string) {
  const panel = await screen.findByRole('region', { name: 'Proposals' })
  const el = await within(panel).findByText(summary)
  return el.closest('li')!
}

describe('the send card', () => {
  it('shows From, To, the subject, the reason and the body as it will go, with the quote collapsed', async () => {
    let p!: PendingAction
    mountApp('#/director/conv_morning', (s) => void (p = seedSend(s)))
    const li = await card(p.summary)
    expect(within(li).getByText('Adam Kowalski <adam.k@mechanics.example>')).toBeTruthy()
    expect(within(li).getByText('matt.purdon@gmail.example')).toBeTruthy()
    expect(within(li).getByText('The Director read mail in this task, so sending needs your approval')).toBeTruthy()
    const frame = (await within(li).findByTitle('Message body (sandboxed)')) as HTMLIFrameElement
    expect(frame.srcdoc).toContain('Option A please.')
    expect(frame.srcdoc).toContain('<details class="riddle_collapsed">')
    expect(frame.srcdoc).toContain('class="riddle_quote"')
    await within(li).findByText('Declining deletes the draft (the Director wrote it).')
  })

  it('1 confirms through the approval dialog and the mail goes', async () => {
    let p!: PendingAction
    const state = mountApp('#/director/conv_morning', (s) => void (p = seedSend(s)))
    const li = await card(p.summary)
    fireEvent.focus(li)
    fireEvent.keyDown(window, { key: '1' })
    const dialog = await screen.findByRole('dialog', { name: /Send "Re: Jeep brakes" to 1 recipient/ })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Send' }))
    await waitFor(() => expect(state.pending.size).toBe(0))
    await waitFor(() => expect(state.messages.some((m) => m.isSent && m.subject === 'Re: Jeep brakes')).toBe(true))
    expect(state.drafts.some((d) => d.subject === 'Re: Jeep brakes')).toBe(false)
  })

  it('3 declines and deletes a draft the Director wrote; a draft you started stays', async () => {
    let theirs!: PendingAction
    let mine!: PendingAction
    const state = mountApp('#/director/conv_morning', (s) => {
      theirs = seedSend(s, { draftId: 'draft_theirs' })
      mine = seedSend(s, { byUser: true, draftId: 'draft_mine', id: 'pend_mine' })
    })
    const li = await card(theirs.summary)
    await within(li).findByText('Declining deletes the draft (the Director wrote it).')
    fireEvent.focus(li)
    fireEvent.keyDown(window, { key: '3' })
    await waitFor(() => expect(state.pending.has(theirs.id)).toBe(false))
    await waitFor(() => expect(state.drafts.some((d) => d.id === 'draft_theirs')).toBe(false))
    const li2 = await card(mine.summary)
    await within(li2).findByText('Declining keeps your draft.')
    fireEvent.click(within(li2).getByRole('button', { name: 'Decline' }))
    await waitFor(() => expect(state.pending.has(mine.id)).toBe(false))
    expect(state.drafts.some((d) => d.id === 'draft_mine')).toBe(true)
  })

  it('Edit opens the composer on the same draft and leaves the proposal pending', async () => {
    let p!: PendingAction
    const state = mountApp('#/director/conv_morning', (s) => void (p = seedSend(s)))
    const li = await card(p.summary)
    fireEvent.click(within(li).getByRole('button', { name: 'Edit' }))
    const composer = await screen.findByRole('dialog', { name: 'Composer' })
    expect(within(composer).getByText('Edit the Director’s draft')).toBeTruthy()
    expect(within(composer).getByText('Sending applies the Director’s proposal.')).toBeTruthy()
    expect(state.pending.has(p.id)).toBe(true)
    expect(useComposer.getState().open?.pending?.id).toBe(p.id)
  })

  it('Apply all applies the conversation’s proposals in order and stops at the first failure', async () => {
    let first!: PendingAction
    let second!: PendingAction
    let third!: PendingAction
    const state = mountApp('#/director/conv_morning', (s) => {
      first = seedSend(s, { draftId: 'draft_a', id: 'pend_a' })
      second = seedSend(s, { draftId: 'draft_b', id: 'pend_b' })
      third = seedSend(s, { draftId: 'draft_c', id: 'pend_c' })
      // The second names a draft that no longer exists, so its send fails.
      s.drafts = s.drafts.filter((d) => d.id !== 'draft_b')
    })
    await card(first.summary)
    fireEvent.click(await screen.findByRole('button', { name: 'Apply all (3)' }))
    await waitFor(() => expect(state.pending.has(first.id)).toBe(false))
    await screen.findByText(/Applied 1 of 3; stopped at/)
    expect(state.pending.has(second.id)).toBe(false)
    expect(state.pending.has(third.id)).toBe(true)
    expect(state.drafts.some((d) => d.id === 'draft_c')).toBe(true)
  })
})
