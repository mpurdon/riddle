/**
 * The composer against the mocks: the client sends only its own words
 * (the signature and the quote are Rust's), autosave settles into one
 * update, and a reply to an alias is sent from that alias.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { mountApp } from '@/test/mountApp'
import { mock } from '@/lib/ipc'
import { invokeAction } from '@/lib/mocks/actions'
import type { MockState } from '@/lib/mocks/state'
import type { Draft } from '@/bindings/Draft'
import { useComposer } from '@/lib/stores'
import { liveEditors } from './RichEditor'

afterEach(() => {
  cleanup()
  useComposer.getState().close()
})

/** Every Action the composer invokes, with its arguments, as the backend would see them. */
function recordActions(state: MockState) {
  const calls: { action: string; args: Record<string, unknown> }[] = []
  mock('invoke_action', (a) => {
    const inv = a.invocation as { action: string; args: Record<string, unknown> }
    calls.push({ action: inv.action, args: inv.args })
    return invokeAction(state, a)
  })
  return calls
}
const editor = () => [...liveEditors][liveEditors.size - 1]
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

describe('the composer', () => {
  it('a new message is created on the first autosave with only the typed words; the signature is not inserted by the client', async () => {
    const state = mountApp('#/inbox')
    const calls = recordActions(state)
    await screen.findAllByRole('option')
    fireEvent.keyDown(window, { key: 'c' })
    const composer = await screen.findByRole('dialog', { name: 'Composer' })
    expect(within(composer).getByText('New message')).toBeTruthy()
    await waitFor(() => expect(liveEditors.size).toBeGreaterThan(0))
    expect(calls.filter((c) => c.action === 'create_draft')).toHaveLength(0)
    editor().commands.insertContent('Hello Priya')
    await waitFor(() => expect(calls.filter((c) => c.action === 'create_draft')).toHaveLength(1), { timeout: 4000 })
    const sent = calls.find((c) => c.action === 'create_draft')!.args.draft as Partial<Draft>
    expect(sent.bodyHtml).toBe('<p>Hello Priya</p>')
    expect(sent.bodyHtml).not.toContain('riddle_signature')
    expect(sent.plainText).toBe(false)
    expect(sent.signature).toBe('account')
    // The mock assembled the signature on the way back, as Rust does, and the editor adopted it.
    await waitFor(() => expect(state.drafts.at(-1)?.bodyHtml).toContain('class="riddle_signature"'))
    await waitFor(() => expect(editor().getHTML()).toContain('riddle_signature'))
  })

  it('autosave sends one update_draft after typing settles, and a reply opens with the quote collapsed', async () => {
    const state = mountApp('#/inbox/dig_work/m_work_datadog_2?reply=1')
    const calls = recordActions(state)
    const composer = await screen.findByRole('dialog', { name: 'Composer' })
    expect(within(composer).getByText('Reply')).toBeTruthy()
    // A reply is created on open, so the quoted original arrives at once.
    await waitFor(() => expect(calls.filter((c) => c.action === 'create_draft')).toHaveLength(1))
    const created = calls.find((c) => c.action === 'create_draft')!.args.draft as Partial<Draft>
    expect(created.inReplyTo).toBe('m_work_datadog_2')
    expect(created.to).toEqual([{ email: 'priya@northwind.example', name: 'Priya Raman' }])
    expect(created.bodyHtml).not.toContain('riddle_quote')
    await waitFor(() => expect(liveEditors.size).toBeGreaterThan(0))
    await waitFor(() => expect(editor().getHTML()).toContain('riddle_quote'))
    expect(within(composer).getByRole('button', { name: 'Show the quoted message' })).toBeTruthy()
    editor().commands.insertContentAt(1, 'Thanks')
    editor().commands.insertContentAt(7, ', ')
    editor().commands.insertContentAt(9, 'Priya')
    await waitFor(() => expect(calls.filter((c) => c.action === 'update_draft')).toHaveLength(1), { timeout: 4000 })
    await sleep(1500)
    expect(calls.filter((c) => c.action === 'update_draft')).toHaveLength(1)
    const updated = calls.find((c) => c.action === 'update_draft')!.args.draft as Partial<Draft>
    expect(updated.bodyHtml).toContain('Thanks, Priya')
    expect(state.drafts.at(-1)!.bodyText).toContain('Thanks, Priya')
  })

  it('the From picker defaults to the alias the original was sent to', async () => {
    const state = mountApp('#/inbox/dig_work/m_work_datadog_2?reply=1', (s) => {
      s.messages.find((x) => x.id === 'm_work_datadog_2')!.to = [{ email: 'mp@northwind.example', name: null }]
    })
    const composer = await screen.findByRole('dialog', { name: 'Composer' })
    const from = await within(composer).findByRole('combobox', { name: 'From' })
    await waitFor(() => expect(from.textContent).toContain('mp@northwind.example'))
    await waitFor(() => expect(state.drafts.at(-1)?.from?.email).toBe('mp@northwind.example'))
  })

  it('the From picker is hidden for an account without aliases', async () => {
    const state = mountApp('#/inbox/dig_personal/m_pers_adam_3?reply=1')
    const composer = await screen.findByRole('dialog', { name: 'Composer' })
    await within(composer).findByRole('combobox', { name: 'To' })
    await waitFor(() => expect(state.drafts.at(-1)?.digId).toBe('dig_personal'))
    expect(useComposer.getState().open?.draft.digId).toBe('dig_personal')
    const from = within(composer).queryByRole('combobox', { name: 'From' })
    expect(from?.textContent ?? null).toBeNull()
  })
})
