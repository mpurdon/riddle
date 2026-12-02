/**
 * Reading a Find and dealing with it are one gesture (`riddle_app::
 * find_reading`): the Finds pane marks what it showed read when the person
 * moves on, a Know Find then moves to Done with a toast that can undo it,
 * `e` on a Find's message in the Inbox or on its page resolves the Find
 * instead of archiving the message, and a list's cursor stays on its row
 * when rows around it come and go.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { act, cleanup, fireEvent, renderHook, screen, waitFor, within } from '@testing-library/react'
import type { Find } from '@/bindings/Find'
import type { Message } from '@/bindings/Message'
import { findsLine } from '@/lib/useAction'
import { useListNav } from '@/lib/useListNav'
import { mockState } from '@/lib/mocks'
import type { MockState } from '@/lib/mocks/state'
import { useToasts } from '@/lib/stores'
import { mountApp } from '@/test/mountApp'
import { readTargets } from './readOnLeave'

afterEach(() => {
  cleanup()
  useToasts.setState({ toasts: [] })
})

const msg = (id: string, labels: string[], digId = 'dig_work') => ({ id, digId, labels }) as unknown as Message
const src = (messageId: string, digId = 'dig_work') => ({ messageId, threadId: 't', digId })
const findOf = (findType: Find['findType'], status: Find['status'], ids: string[]) => ({ findType, status, sources: ids.map((id) => src(id)) })

describe('what the Finds pane marks read on leaving', () => {
  it('names the unread mail it showed, and the shown message when it is not a source', () => {
    const ms = [msg('a', ['UNREAD']), msg('b', []), msg('c', ['UNREAD'])]
    expect(readTargets(findOf('do', 'open', ['a', 'b']), ms, ms[0])).toEqual([['dig_work', ['a']]])
    expect(readTargets(findOf('do', 'open', ['b']), ms, ms[2])).toEqual([['dig_work', ['c']]])
  })

  it('names an open Know Find’s mail even when it is all read already, since the read closes it', () => {
    const ms = [msg('a', []), msg('b', [])]
    expect(readTargets(findOf('know', 'open', ['a', 'b']), ms, ms[0])).toEqual([['dig_work', ['a', 'b']]])
    // A Do Find read already has nothing to mark.
    expect(readTargets(findOf('do', 'open', ['a']), ms, ms[0])).toEqual([])
    // Nor a Know Find that is closed.
    expect(readTargets(findOf('know', 'resolved', ['a']), ms, ms[0])).toEqual([])
  })

  it('leaves out mail the pane never loaded', () => {
    expect(readTargets(findOf('know', 'open', ['elsewhere']), [], undefined)).toEqual([])
  })
})

describe('the toast after a read or an unread', () => {
  it('says when a read closed a Know Find or an unread opened one', () => {
    expect(findsLine('mark_read', { marked: 1, findsDone: [{ id: 'f', title: 'T' }] })).toBe('its Know Find done')
    expect(findsLine('mark_read', { marked: 2, findsDone: [{ id: 'f' }, { id: 'g' }] })).toBe('2 Know Finds done')
    expect(findsLine('mark_unread', { marked: 1, findsReopened: [{ id: 'f' }] })).toBe('its Know Find open again')
    expect(findsLine('mark_read', { marked: 1 })).toBeNull()
    expect(findsLine('star_messages', { findsDone: [{ id: 'f' }] })).toBeNull()
  })
})

describe('the list cursor', () => {
  const rows = (...ids: string[]) => ids.map((id) => ({ id }))

  it('stays on its row when a row above it leaves or new mail arrives on top', () => {
    const { result, rerender } = renderHook(({ items }) => useListNav(items), { initialProps: { items: rows('a', 'b', 'c', 'd') } })
    act(() => result.current.setCursor(2))
    expect(result.current.current?.id).toBe('c')
    rerender({ items: rows('b', 'c', 'd') })
    expect(result.current.current?.id).toBe('c')
    rerender({ items: rows('new', 'b', 'c', 'd') })
    expect(result.current.current?.id).toBe('c')
  })

  it('hands the place to the next row when its own row leaves, and to the last when it was last', () => {
    const { result, rerender } = renderHook(({ items }) => useListNav(items), { initialProps: { items: rows('a', 'b', 'c') } })
    act(() => result.current.setCursor(1))
    rerender({ items: rows('a', 'c') })
    expect(result.current.current?.id).toBe('c')
    rerender({ items: rows('a') })
    expect(result.current.current?.id).toBe('a')
  })
})

/** Reading at once, so leaving a Find after any look counts. */
const readAtOnce = (s: MockState) => {
  s.settings = { ...s.settings, compose: { ...s.settings.compose, markReadAfter: 'at_once' } }
}
const unreadMessage = (s: MockState, id: string) => {
  const m = s.messages.find((x) => x.id === id)!
  m.labels = [...new Set([...m.labels, 'UNREAD'])]
}
const isUnread = (id: string) => mockState().messages.find((m) => m.id === id)!.labels.includes('UNREAD')
const findStatus = (id: string) => mockState().finds.find((f) => f.id === id)!

/**
 * The cursor is on this Find and the pane shows its own mail: a thread that
 * is loading shows no message, so the sender in the article is this one's.
 */
async function shows(list: HTMLElement, row: string, sender: string) {
  await waitFor(() => {
    expect(within(list).getAllByRole('option').find((o) => o.getAttribute('aria-selected') === 'true')?.textContent).toContain(row)
    expect(within(screen.getByRole('article', { name: 'Message' })).getByText(sender, { exact: true })).toBeTruthy()
  })
}

describe('the Finds pane', () => {
  it('moving on from a Know Find marks its mail read, moves it to Done and says so with Undo', async () => {
    mountApp('#/finds/find_know_aws', (s) => {
      readAtOnce(s)
      Object.assign(s.finds.find((f) => f.id === 'find_know_aws')!, { status: 'open', snoozedUntil: null })
      unreadMessage(s, 'm_work_aws')
    })
    const list = await screen.findByRole('listbox', { name: 'Finds' })
    await shows(list, 'AWS Budgets: northwind-prod', 'AWS Budgets')
    expect(isUnread('m_work_aws')).toBe(true)

    // Know is the last group, so move up to leave it.
    fireEvent.keyDown(window, { key: 'k' })
    await waitFor(() => expect(isUnread('m_work_aws')).toBe(false))
    await waitFor(() => expect(findStatus('find_know_aws')).toMatchObject({ status: 'resolved', resolvedBy: 'read' }))
    const toast = await waitFor(() => {
      const t = useToasts.getState().toasts.find((x) => x.title.startsWith('Done: “AWS Budgets'))
      expect(t).toBeTruthy()
      return t!
    })
    expect(toast.body).toContain('You read it')

    // Undo marks it unread and opens the Find again.
    await act(async () => {
      await toast.action!.onClick()
    })
    await waitFor(() => expect(findStatus('find_know_aws').status).toBe('open'))
    expect(isUnread('m_work_aws')).toBe(true)
  })

  it('moving on from a Do Find marks its mail read and leaves it open', async () => {
    mountApp('#/finds/find_do_deploy', (s) => {
      readAtOnce(s)
      unreadMessage(s, 'm_work_deploy')
    })
    await shows(await screen.findByRole('listbox', { name: 'Finds' }), 'Deploy the outbox hotfix', 'Priya Raman')
    fireEvent.keyDown(window, { key: 'j' })
    await waitFor(() => expect(isUnread('m_work_deploy')).toBe(false))
    expect(findStatus('find_do_deploy').status).toBe('open')
    expect(useToasts.getState().toasts.some((t) => t.title.startsWith('Done:'))).toBe(false)
  })
})

describe('Done on a Find’s message', () => {
  it('e on the message page resolves its Find and reads it, and does not archive it', async () => {
    mountApp('#/inbox/dig_work/m_work_deploy', (s) => unreadMessage(s, 'm_work_deploy'))
    await screen.findByRole('button', { name: 'Done' })
    fireEvent.keyDown(window, { key: 'e' })
    await waitFor(() => expect(findStatus('find_do_deploy').status).toBe('resolved'))
    expect(isUnread('m_work_deploy')).toBe(false)
    const m = mockState().classifications.get('m_work_deploy')
    expect(m?.disposition).toEqual({ kind: 'find', find_type: 'do' })
    // The Find is closed, so the page offers Archive again and not Done.
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Done' })).toBeNull())
  })

  it('in the Inbox, Done on a Find’s row resolves the Find and the row stays, read', async () => {
    mountApp('#/inbox', (s) => unreadMessage(s, 'm_work_deploy'))
    fireEvent.click(await screen.findByText('Deploy the outbox hotfix once #412 lands'))
    fireEvent.click(await screen.findByRole('button', { name: /^Done/ }))
    await waitFor(() => expect(findStatus('find_do_deploy').status).toBe('resolved'))
    expect(isUnread('m_work_deploy')).toBe(false)
    expect(mockState().classifications.get('m_work_deploy')?.disposition).toEqual({ kind: 'find', find_type: 'do' })
    expect(screen.getAllByText('Deploy the outbox hotfix once #412 lands').length).toBeGreaterThan(0)
  })

  it('a message with no open Find has no Done, and e archives it as before', async () => {
    mountApp('#/inbox/dig_work/m_work_datadog')
    await screen.findByRole('button', { name: 'Archive' })
    expect(screen.queryByRole('button', { name: 'Done' })).toBeNull()
  })
})
