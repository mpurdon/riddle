/**
 * The message page as a Mac app (docs/DAILY_DRIVER_PLAN.md §10) against the
 * mocks: a message with a calendar part gets the invite card, whose Open in
 * Calendar fetches the .ics and opens it; ⌘P prints the body's frame; ⌘O
 * opens the message in its own window (a tab, in a browser).
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { mountApp } from '@/test/mountApp'
import { listMessages } from '@/lib/mocks/queries'

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const firstPage = { cursor: null, limit: 50 }

describe('the invite card', () => {
  it('shows the invitation above the body and Open in Calendar fetches the .ics then opens it', async () => {
    const state = mountApp('#/inbox/dig_personal/m_pers_dentist')
    const card = await screen.findByRole('region', { name: 'Calendar invitation' })
    expect(within(card).getByText('appointment Thursday 09:30 with Dr Amara')).toBeTruthy()
    expect(within(card).getByText('Not answered yet')).toBeTruthy()
    expect(within(card).getByText('BrightSmile Dental <reminders@brightsmile.example>')).toBeTruthy()
    expect(within(card).getByText('2 people')).toBeTruthy()
    // When: the day in the locale's words, then a start–end time in local hours.
    expect(within(card).getByText(/^[A-Z][a-z]{2}.*, \d{2}:\d{2}–\d{2}:\d{2}$/)).toBeTruthy()
    fireEvent.click(within(card).getByRole('button', { name: 'Open in Calendar' }))
    await waitFor(() => expect(state.attachmentOpens).toHaveLength(1))
    expect(state.attachmentOpens[0]).toMatch(/invite\.ics$/)
    expect(state.fetchedAttachments.has('dig_personal/m_pers_dentist/att_m_pers_dentist_0')).toBe(true)
  })

  it('a message without a calendar part has no card', async () => {
    mountApp('#/inbox/dig_work/m_work_pr412')
    await screen.findByLabelText('Back')
    await screen.findByTitle('Message body (sandboxed)')
    expect(screen.queryByRole('region', { name: 'Calendar invitation' })).toBeNull()
  })
})

describe('print and open in a window', () => {
  it('⌘P prints the message body’s frame', async () => {
    mountApp('#/inbox/dig_work/m_work_pr412')
    await screen.findByLabelText('Back')
    const frame = (await screen.findByTitle('Message body (sandboxed)')) as HTMLIFrameElement
    const framePrint = vi.fn()
    Object.defineProperty(frame.contentWindow, 'print', { value: framePrint, configurable: true })
    const pagePrint = vi.fn()
    Object.defineProperty(window, 'print', { value: pagePrint, configurable: true })
    fireEvent.keyDown(window, { key: 'p', metaKey: true, ctrlKey: true })
    expect(framePrint).toHaveBeenCalledTimes(1)
    expect(pagePrint).not.toHaveBeenCalled()
    // The toolbar button does the same.
    fireEvent.click(screen.getByRole('button', { name: 'Print' }))
    expect(framePrint).toHaveBeenCalledTimes(2)
  })

  it('⌘O on the page and on a list row opens the message route in its own window', async () => {
    const state = mountApp('#/inbox')
    const items = listMessages(state, { digId: null, filter: {}, page: firstPage }).items
    const open = vi.fn((_url?: string | URL, _target?: string, _features?: string) => ({}) as Window)
    Object.defineProperty(window, 'open', { value: open, configurable: true })
    await screen.findAllByRole('option')
    fireEvent.keyDown(window, { key: 'o', metaKey: true, ctrlKey: true })
    expect(open).toHaveBeenCalledTimes(1)
    expect(String(open.mock.calls[0][0])).toContain(`#/message/${items[0].digId}/${items[0].id}`)
    window.location.hash = `#/inbox/${items[1].digId}/${items[1].id}`
    await screen.findByLabelText('Back')
    fireEvent.click(await screen.findByRole('button', { name: 'Open in its own window' }))
    await waitFor(() => expect(open).toHaveBeenCalledTimes(2))
    expect(String(open.mock.calls[1][0])).toContain(`#/message/${items[1].digId}/${items[1].id}`)
    // The palette lists both, from the one table.
    fireEvent.keyDown(window, { key: 'k', metaKey: true, ctrlKey: true })
    const input = await screen.findByRole('combobox', { name: 'Command' })
    fireEvent.change(input, { target: { value: 'print' } })
    expect(await screen.findByRole('option', { name: /Print the message/ })).toBeTruthy()
  })
})
