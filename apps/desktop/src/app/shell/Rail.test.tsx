/**
 * The rail by level, against the mocks. What this guards: Essentials is
 * five entries (six with a model), Everything is the full set without the
 * developer pages, Developer adds Signals and Developer, and the footer
 * switch saves the level through the same Action as Settings, with the
 * Developer flag following the level and never the other way round. The
 * mail entries carry their unread count, as Gmail's sidebar does: Priority,
 * Inbox, Spoil and Contamination each show the bold rows their page opens
 * on, and the number moves when mail is read. At Essentials, Mail shows the
 * Inbox's and Set aside the two set-aside lists'.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { mockState } from '@/lib/mocks'
import { listMessages, unreadCounts } from '@/lib/mocks/queries'
import type { MockState } from '@/lib/mocks/state'
import { atLevel, railEntries } from '@/test/level'
import { mountApp } from '@/test/mountApp'

afterEach(() => cleanup())

describe('the rail by level', () => {
  it('shows five entries at Essentials without a model, and offers everything in the footer', async () => {
    mountApp('#/', atLevel('essentials', false))
    expect(await railEntries()).toEqual(['Today', 'Needs you', 'Mail', 'Set aside', 'Settings'])
    expect(screen.getByRole('button', { name: 'Show everything' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Show less' })).toBeNull()
  })

  it('adds the Director at Essentials once a model is set', async () => {
    mountApp('#/', atLevel('essentials'))
    expect(await railEntries()).toEqual(['Today', 'Needs you', 'Mail', 'Set aside', 'Director', 'Settings'])
  })

  it('shows the full set at Everything, without Signals and Developer, and offers less', async () => {
    mountApp('#/', atLevel('everything'))
    const entries = await railEntries()
    for (const label of ['Summary', 'Finds', 'Unresolved', 'Priority', 'Inbox', 'Spoil', 'Contamination', 'Meshes', 'Packs', 'Rule check', 'Strata', 'Labels', 'Director', 'Expeditions', 'Activity', 'Settings']) {
      expect(entries, label).toContain(label)
    }
    expect(entries).not.toContain('Signals')
    expect(entries).not.toContain('Developer')
    expect(screen.getByRole('button', { name: 'Show less' })).toBeTruthy()
  })

  it('shows Signals and Developer only at Developer', async () => {
    mountApp('#/', atLevel('developer'))
    const entries = await railEntries()
    expect(entries).toContain('Signals')
    expect(entries).toContain('Developer')
    expect(screen.queryByRole('button', { name: /^Show (everything|less)$/ })).toBeNull()
  })

  it('the footer switch saves the level through save_settings, and the flag follows the level', async () => {
    mountApp('#/', atLevel('essentials'))
    fireEvent.click(await screen.findByRole('button', { name: 'Show everything' }))
    await waitFor(() => expect(mockState().settings.uiLevel).toBe('everything'))
    expect(mockState().settings.developerMode).toBe(false)
    await waitFor(async () => expect(await railEntries()).toContain('Meshes'))
    fireEvent.click(await screen.findByRole('button', { name: 'Show less' }))
    await waitFor(() => expect(mockState().settings.uiLevel).toBe('essentials'))
    await waitFor(async () => expect(await railEntries()).toEqual(['Today', 'Needs you', 'Mail', 'Set aside', 'Director', 'Settings']))
  })
})

const unread = (s: MockState, ids: string[]) => {
  for (const m of s.messages) if (ids.includes(m.id)) m.labels = [...new Set([...m.labels, 'UNREAD'])]
}

const rail = () => screen.findByRole('navigation', { name: 'Sections' })

describe('unread counts in the rail', () => {
  it('shows each mail entry’s unread count, as its page counts it', async () => {
    mountApp('#/finds', (s) => unread(s, ['m_work_deploy', 'm_work_datadog']))
    const nav = await rail()
    const want = unreadCounts(mockState(), null)
    expect(want.inbox).toBeGreaterThan(0)
    expect(await within(nav).findByRole('link', { name: `Inbox, ${want.inbox} unread` })).toBeTruthy()
    for (const [label, n] of [
      ['Priority', want.priority],
      ['Spoil', want.spoil],
      ['Contamination', want.contamination],
    ] as const) {
      within(nav).getByRole('link', { name: n ? `${label}, ${n} unread` : label })
    }
  })

  it('counts down when a message is read', async () => {
    // Read by hand with ⇧I on the cursor row, not by looking at it.
    let first = ''
    mountApp('#/inbox', (s) => {
      first = listMessages(s, { digId: null, filter: {}, page: { cursor: null, limit: 50 } }).items[0].id
      unread(s, [first])
      s.settings = { ...s.settings, compose: { ...s.settings.compose, markReadAfter: 'never' } }
    })
    const nav = await rail()
    await screen.findAllByRole('option')
    const before = unreadCounts(mockState(), null).inbox
    await within(nav).findByRole('link', { name: `Inbox, ${before} unread` })
    fireEvent.keyDown(window, { key: 'I', shiftKey: true })
    await waitFor(() => expect(mockState().messages.find((m) => m.id === first)!.labels).not.toContain('UNREAD'))
    await within(nav).findByRole('link', { name: before > 1 ? `Inbox, ${before - 1} unread` : 'Inbox' })
  })

  it('at Essentials, Mail carries the Inbox’s count and Set aside the set-aside mail’s', async () => {
    mountApp('#/finds', (s) => {
      atLevel('essentials')(s)
      unread(s, ['m_work_deploy', 'm_work_datadog'])
    })
    const nav = await rail()
    const want = unreadCounts(mockState(), null)
    await within(nav).findByRole('link', { name: `Mail, ${want.inbox} unread` })
    const aside = want.spoil + want.contamination
    within(nav).getByRole('link', { name: aside ? `Set aside, ${aside} unread` : 'Set aside' })
  })
})
