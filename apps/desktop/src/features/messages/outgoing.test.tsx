/**
 * Files out and sending (docs/DAILY_DRIVER_PLAN.md §6, §8) against the
 * mocks: a forward carries the original's files as chips and sends them
 * with the draft; the 25 MB limit disables Send with Rust's reason and an
 * attach over it is refused; a send with the delay on shows the countdown
 * toast whose Undo reopens the composer; Send later schedules the draft
 * into the Outbox, which the mail column lists and the Outbox page empties.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { mountApp } from '@/test/mountApp'
import { mock } from '@/lib/ipc'
import { invokeAction } from '@/lib/mocks/actions'
import type { MockState } from '@/lib/mocks/state'
import { u64 } from '@/lib/format'
import { useComposer, useToasts } from '@/lib/stores'

afterEach(() => {
  cleanup()
  useComposer.getState().close()
  useToasts.setState({ toasts: [] })
  for (const k of Object.keys(localStorage)) if (k.startsWith('riddle.mailColumn.')) localStorage.removeItem(k)
})

function recordActions(state: MockState) {
  const calls: { action: string; args: Record<string, unknown> }[] = []
  mock('invoke_action', (a) => {
    const inv = a.invocation as { action: string; args: Record<string, unknown>; pendingId: string | null }
    // One entry per Action: the confirming re-invocation of an in_place_undo tier is the same call.
    if (!inv.pendingId) calls.push({ action: inv.action, args: inv.args })
    return invokeAction(state, a)
  })
  return calls
}

const composer = () => screen.findByRole('dialog', { name: 'Composer' })

async function addRecipient(dialog: HTMLElement, address: string) {
  const to = await within(dialog).findByRole('combobox', { name: 'To' })
  fireEvent.change(to, { target: { value: address } })
  fireEvent.keyDown(to, { key: ',' })
}

const MB = 1024 * 1024

/** The dev mock starts on Hold, which refuses a send outright; these tests send. */
const allowWrites = (s: MockState) => {
  s.writes = 'allow'
}

describe('attachments on the way out', () => {
  it('a forward carries the original’s files as chips, a chip can be removed, and the rest go with the draft', async () => {
    const state = mountApp('#/inbox/dig_consulting/m_cons_invoice?forward=1', allowWrites)
    const calls = recordActions(state)
    const dialog = await composer()
    expect(within(dialog).getByText('Forward')).toBeTruthy()
    const chips = await within(dialog).findByRole('list', { name: 'Attachments to send' })
    expect(within(chips).getByText('invoice-2024-117.pdf')).toBeTruthy()
    expect(within(chips).getByText('fwd')).toBeTruthy()
    expect(within(dialog).getByText('1 file, 82 KB')).toBeTruthy()
    const draft = state.drafts.at(-1)!
    expect(draft.attachments).toHaveLength(1)
    expect(draft.attachments[0].source).toEqual({ kind: 'forwarded', messageId: 'm_cons_invoice', attachmentId: 'att_m_cons_invoice_0' })
    // A second file arrives by the paperclip (the mock picker answers two fixed paths).
    const attach = within(dialog).getByRole('button', { name: 'Attach' })
    fireEvent.pointerDown(attach, { button: 0, pointerType: 'mouse' })
    fireEvent.click(attach)
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Attach files…' }))
    await within(chips).findByText('harbor-plan.pdf')
    await within(chips).findByText('site-photo.jpg')
    expect(calls.filter((c) => c.action === 'add_draft_attachment')).toHaveLength(2)
    expect(calls.find((c) => c.action === 'add_draft_attachment')!.args.source).toEqual({ kind: 'local', path: '/tmp/riddle-mock/Documents/harbor-plan.pdf' })
    expect(within(dialog).getByText('3 files, 4.3 MB')).toBeTruthy()
    // Removing the photo is its own Action; the chip goes with the draft's row.
    fireEvent.click(within(chips).getByRole('button', { name: 'Remove site-photo.jpg' }))
    await waitFor(() => expect(within(chips).queryByText('site-photo.jpg')).toBeNull())
    expect(state.drafts.at(-1)!.attachments.map((a) => a.filename)).toEqual(['invoice-2024-117.pdf', 'harbor-plan.pdf'])
    await addRecipient(dialog, 'dana@ledgerly.example')
    fireEvent.click(within(dialog).getByRole('button', { name: /^Send$/ }))
    await waitFor(() => expect(calls.some((c) => c.action === 'send_message')).toBe(true))
    await waitFor(() => expect(state.drafts.find((d) => d.id === draft.id)?.sendAt).toBeTruthy())
    // The scheduled draft still carries both files: the job sends what the chips showed.
    expect(state.drafts.find((d) => d.id === draft.id)!.attachments.map((a) => a.filename)).toEqual(['invoice-2024-117.pdf', 'harbor-plan.pdf'])
  })

  it('over 25 MB Send is off with Rust’s reason until a chip goes, and an attach that would pass the limit is refused', async () => {
    const state = mountApp('#/inbox/dig_consulting/m_cons_invoice?forward=1', (s) => {
      s.messages.find((m) => m.id === 'm_cons_invoice')!.attachments[0].sizeBytes = u64(31 * MB)
      s.mockFiles['/tmp/riddle-mock/Dropped/big.zip'] = { sizeBytes: 20 * MB, mimeType: 'application/zip' }
    })
    const dialog = await composer()
    await addRecipient(dialog, 'dana@ledgerly.example')
    const reason = "Attachments total 31.0 MB; Gmail's limit is 25 MB"
    // Send and the Send later arrow both carry the reason; the footer says it too.
    expect(await within(dialog).findAllByLabelText(reason)).toHaveLength(2)
    expect(within(dialog).getAllByText(reason).length).toBeGreaterThan(0)
    const chips = within(dialog).getByRole('list', { name: 'Attachments to send' })
    fireEvent.click(within(chips).getByRole('button', { name: 'Remove invoice-2024-117.pdf' }))
    await waitFor(() => expect(within(dialog).queryAllByLabelText(reason)).toHaveLength(0))
    expect(state.drafts.at(-1)!.attachments).toHaveLength(0)
    // A drop in a browser tab has no path: the file stands in with a mock one; 6 MB first, then 20 MB more is over.
    state.mockFiles['/tmp/riddle-mock/Dropped/plans.pdf'] = { sizeBytes: 6 * MB, mimeType: 'application/pdf' }
    const panel = dialog.querySelector('[data-dropping], .relative.flex.min-h-0')!
    fireEvent.drop(panel, { dataTransfer: { files: [new File(['x'], 'plans.pdf', { type: 'application/pdf' })], types: ['Files'] } })
    // The chip list left with its last chip; the drop mounts a new one.
    await waitFor(() => expect(within(within(dialog).getByRole('list', { name: 'Attachments to send' })).getByText('plans.pdf')).toBeTruthy())
    fireEvent.drop(panel, { dataTransfer: { files: [new File(['x'], 'big.zip', { type: 'application/zip' })], types: ['Files'] } })
    expect(await screen.findByText("Attachments total 26.0 MB; Gmail's limit is 25 MB")).toBeTruthy()
    expect(state.drafts.at(-1)!.attachments.map((a) => a.filename)).toEqual(['plans.pdf'])
  })
})

describe('undo send and send later', () => {
  it('Send with the delay on closes the composer and shows "Sending in 10 s" with Undo; Undo cancels and reopens the draft', async () => {
    const state = mountApp('#/inbox', allowWrites)
    const calls = recordActions(state)
    await screen.findAllByRole('option')
    fireEvent.keyDown(window, { key: 'c' })
    const dialog = await composer()
    await addRecipient(dialog, 'priya@northwind.example')
    fireEvent.change(within(dialog).getByLabelText('Subject'), { target: { value: 'Seats for the renewal' } })
    fireEvent.click(within(dialog).getByRole('button', { name: /^Send$/ }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Composer' })).toBeNull())
    const toast = await screen.findByText(/^Sending in (10|9) s$/)
    const draft = state.drafts.find((d) => d.subject === 'Seats for the renewal')!
    expect(draft.sendAt).toBeTruthy()
    expect(state.jobs.some((j) => j.kind === 'send_scheduled' && j.status.state === 'queued')).toBe(true)
    // No dialog asked first: with the delay on the delay is the confirmation.
    expect(calls.filter((c) => c.action === 'send_message')).toHaveLength(1)
    expect(screen.queryByRole('dialog', { name: /Send/ })).toBeNull()
    const undo = within(toast.closest('[role="status"]')!).getByRole('button', { name: 'Undo' })
    fireEvent.click(undo)
    await waitFor(() => expect(state.drafts.find((d) => d.id === draft.id)?.sendAt).toBeNull())
    expect(state.jobs.find((j) => j.kind === 'send_scheduled')?.status.state).toBe('cancelled')
    const reopened = await composer()
    expect(within(reopened).getByLabelText('Subject')).toHaveProperty('value', 'Seats for the renewal')
    expect(await screen.findByText('Send cancelled; the draft is open again')).toBeTruthy()
  })

  it('with a short delay the toast becomes "Sent" once the draft has left the Outbox', async () => {
    const state = mountApp('#/inbox', (s) => {
      allowWrites(s)
      s.settings.compose.undoSendSeconds = 1
    })
    await screen.findAllByRole('option')
    fireEvent.keyDown(window, { key: 'c' })
    const dialog = await composer()
    await addRecipient(dialog, 'priya@northwind.example')
    fireEvent.change(within(dialog).getByLabelText('Subject'), { target: { value: 'Quick one' } })
    fireEvent.click(within(dialog).getByRole('button', { name: /^Send$/ }))
    const toast = (await screen.findByText(/^Sending in 1 s$/)).closest('[role="status"]') as HTMLElement
    // The toast changes in place: the delay runs, the job sends, the Outbox no longer lists the draft.
    expect(await within(toast).findByText('Sent', {}, { timeout: 6000 })).toBeTruthy()
    expect(within(toast).queryByRole('button', { name: 'Undo' })).toBeNull()
    expect(state.drafts.some((d) => d.subject === 'Quick one')).toBe(false)
    expect(state.messages.find((m) => m.subject === 'Quick one')?.isSent).toBe(true)
    expect(state.activity.find((a) => a.action === 'send_message')?.summary).toContain('Quick one')
  })

  it('Send later schedules for tomorrow morning; the Outbox row counts it and Cancel send on the Outbox page clears it', async () => {
    const state = mountApp('#/inbox', allowWrites)
    const calls = recordActions(state)
    await screen.findAllByRole('option')
    const nav = screen.getByRole('navigation', { name: 'Mail places' })
    expect(within(nav).queryByRole('button', { name: /^Outbox/ })).toBeNull()
    fireEvent.keyDown(window, { key: 'c' })
    const dialog = await composer()
    await addRecipient(dialog, 'priya@northwind.example')
    fireEvent.change(within(dialog).getByLabelText('Subject'), { target: { value: 'Monday notes' } })
    const later = within(dialog).getByRole('button', { name: 'Send later' })
    fireEvent.pointerDown(later, { button: 0, pointerType: 'mouse' })
    fireEvent.click(later)
    fireEvent.click(await screen.findByRole('menuitem', { name: /Tomorrow morning/ }))
    await waitFor(() => expect(calls.some((c) => c.action === 'send_message' && typeof c.args.sendAt === 'string')).toBe(true))
    const sendAt = new Date(calls.find((c) => c.action === 'send_message')!.args.sendAt as string)
    const tomorrow = new Date()
    tomorrow.setDate(tomorrow.getDate() + 1)
    expect(sendAt.toDateString()).toBe(tomorrow.toDateString())
    expect(sendAt.getHours()).toBe(8)
    expect(await screen.findByText(/^Scheduled for /)).toBeTruthy()
    const row = await within(nav).findByRole('button', { name: /^Outbox/ })
    expect(row.textContent).toContain('1')
    fireEvent.click(row)
    await waitFor(() => expect(window.location.hash).toBe('#/inbox?place=outbox'))
    const outbox = await screen.findByRole('list', { name: 'Outbox' })
    expect(within(outbox).getByText('Monday notes')).toBeTruthy()
    expect(within(outbox).getByText(/^Sends /)).toBeTruthy()
    fireEvent.click(within(outbox).getByRole('button', { name: 'Cancel send' }))
    await waitFor(() => expect(state.drafts.find((d) => d.subject === 'Monday notes')?.sendAt).toBeNull())
    expect(await screen.findByText(/^Cancelled the send; the draft is open again/)).toBeTruthy()
    await waitFor(() => expect(within(nav).queryByRole('button', { name: /^Outbox/ })).toBeNull())
    expect(await screen.findByText('Nothing waiting to send.')).toBeTruthy()
  })

  it('⌘⇧↵ opens the Send later picker and a picked time schedules the draft', async () => {
    const state = mountApp('#/inbox', allowWrites)
    await screen.findAllByRole('option')
    fireEvent.keyDown(window, { key: 'c' })
    const dialog = await composer()
    await addRecipient(dialog, 'priya@northwind.example')
    fireEvent.keyDown(window, { key: 'Enter', metaKey: true, ctrlKey: true, shiftKey: true })
    const picker = await screen.findByRole('dialog', { name: 'Send later' })
    const input = within(picker).getByLabelText('Send at')
    const at = new Date()
    at.setDate(at.getDate() + 3)
    at.setHours(14, 30, 0, 0)
    const pad = (n: number) => String(n).padStart(2, '0')
    fireEvent.change(input, { target: { value: `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}T14:30` } })
    fireEvent.click(within(picker).getByRole('button', { name: /^Send / }))
    await waitFor(() => expect(state.drafts.at(-1)?.sendAt).toBe(at.toISOString()))
  })
})
