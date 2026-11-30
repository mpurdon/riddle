/**
 * The dwell before an open message is marked read: it fires after the
 * setting's delay, it is cancelled when the row changes first, and a row
 * Riddle hid (Spoil, Contamination) is never marked by opening it.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, renderHook } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { registerMocks, resetMockState } from '@/lib/mocks'
import type { MockState } from '@/lib/mocks/state'
import { dwellMs, markReadAfterOf, useMarkReadOnOpen, type OpenMessage } from './markRead'

describe('the mark-read-after setting', () => {
  it('reads compose.markReadAfter through a guard and defaults to one second', () => {
    expect(markReadAfterOf(undefined)).toBe('1s')
    expect(markReadAfterOf({})).toBe('1s')
    expect(markReadAfterOf({ compose: { markReadAfter: 'bogus' } })).toBe('1s')
    expect(markReadAfterOf({ compose: { markReadAfter: 'never' } })).toBe('never')
    expect(markReadAfterOf({ compose: { markReadAfter: 'at_once' } })).toBe('at_once')
    expect(markReadAfterOf({ compose: { markReadAfter: '3s' } })).toBe('3s')
  })
  it('turns the setting into a dwell, with never as no timer at all', () => {
    expect(dwellMs('never')).toBeNull()
    expect(dwellMs('at_once')).toBe(0)
    expect(dwellMs('1s')).toBe(1000)
    expect(dwellMs('3s')).toBe(3000)
  })
})

describe('marking a message read on open', () => {
  let state: MockState
  // One client per test: a client made in the wrapper's render is a new one on every rerender, which restarts every timer.
  let qc: QueryClient
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  const unread = (i: number): OpenMessage => {
    const m = state.messages[i]
    if (!m.labels.includes('UNREAD')) m.labels = [...m.labels, 'UNREAD']
    return { digId: m.digId, id: m.id, labels: m.labels, disposition: { kind: 'find', find_type: 'respond' } }
  }
  const isUnread = (id: string) => state.messages.find((m) => m.id === id)!.labels.includes('UNREAD')
  /** The mark lands a few microtasks after the timer fires; `vi.waitFor` advances the fake clock by `interval` per check. */
  const read = (id: string) => vi.waitFor(() => expect(isUnread(id)).toBe(false), { timeout: 600, interval: 20 })

  beforeEach(() => {
    state = resetMockState()
    registerMocks()
    qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
    vi.useFakeTimers()
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
  })

  it('marks the row read once it has held for the dwell, and not before', async () => {
    const a = unread(0)
    renderHook(({ target }) => useMarkReadOnOpen(target, true), { wrapper, initialProps: { target: a } })
    await vi.advanceTimersByTimeAsync(900)
    expect(isUnread(a.id)).toBe(true)
    await read(a.id)
  })

  it('cancels the timer when the selection moves before it fires', async () => {
    const a = unread(0)
    const b = unread(1)
    const h = renderHook(({ target }) => useMarkReadOnOpen(target, true), { wrapper, initialProps: { target: a } })
    await vi.advanceTimersByTimeAsync(600)
    h.rerender({ target: b })
    await vi.advanceTimersByTimeAsync(600)
    // A held j/k: the first row never reached its dwell; the second has not yet.
    expect(isUnread(a.id)).toBe(true)
    expect(isUnread(b.id)).toBe(true)
    await read(b.id)
    expect(isUnread(a.id)).toBe(true)
  })

  it('never marks a Spoil row, nor any row while a review page shows it, nor before the message is ready', async () => {
    const spoil = { ...unread(0), disposition: { kind: 'spoil' } as const }
    renderHook(() => useMarkReadOnOpen(spoil, true), { wrapper })
    await vi.advanceTimersByTimeAsync(5000)
    expect(isUnread(spoil.id)).toBe(true)
    const b = unread(1)
    renderHook(() => useMarkReadOnOpen(b, true, true), { wrapper })
    await vi.advanceTimersByTimeAsync(5000)
    expect(isUnread(b.id)).toBe(true)
    const c = unread(2)
    renderHook(() => useMarkReadOnOpen(c, false), { wrapper })
    await vi.advanceTimersByTimeAsync(5000)
    expect(isUnread(c.id)).toBe(true)
  })

  it('a row marked unread while it stays open is not read again until it is opened again', async () => {
    const a = unread(0)
    const h = renderHook(({ target }) => useMarkReadOnOpen(target, true), { wrapper, initialProps: { target: a } })
    await vi.advanceTimersByTimeAsync(900)
    await read(a.id)
    // ⇧U while the row is still on screen: the same open, so no second dwell.
    const m = state.messages[0]
    m.labels = [...m.labels, 'UNREAD']
    h.rerender({ target: { ...a, labels: m.labels } })
    await vi.advanceTimersByTimeAsync(5000)
    expect(isUnread(a.id)).toBe(true)
    // Opened again (another row between): a fresh dwell.
    h.rerender({ target: unread(1) })
    h.rerender({ target: { ...a, labels: m.labels } })
    await vi.advanceTimersByTimeAsync(900)
    await read(a.id)
  })

  it('unmounting cancels the dwell', async () => {
    const a = unread(0)
    const h = renderHook(() => useMarkReadOnOpen(a, true), { wrapper })
    await vi.advanceTimersByTimeAsync(500)
    h.unmount()
    await vi.advanceTimersByTimeAsync(2000)
    expect(isUnread(a.id)).toBe(true)
  })
})
