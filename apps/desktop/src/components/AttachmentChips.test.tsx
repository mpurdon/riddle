/**
 * The chips do things: Open fetches once (a ring while it does) and opens
 * from the cache after; Quick Look and Save sit on hover; an attachment
 * without an id says so; and Open from Contamination asks first, naming
 * the disposition and the reason, while Save does not.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { AttachmentMeta } from '@/bindings/AttachmentMeta'
import type { Disposition } from '@/bindings/Disposition'
import { mockState, registerMocks, resetMockState } from '@/lib/mocks'
import { MOCK_DOWNLOADS } from '@/lib/attachments'

// The Quick Look button exists on a Mac only; jsdom's platform is empty, and `isMac` is read when the module loads.
vi.hoisted(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }))
const { AttachmentChips } = await import('./AttachmentChips')

afterEach(() => cleanup())

function setup(disposition: Disposition | null = null, reason: string | null = null) {
  resetMockState()
  registerMocks()
  const m = mockState().messages.find((x) => x.attachments.length >= 2)!
  const attachments: AttachmentMeta[] = [...m.attachments, { filename: 'no-id.bin', mimeType: 'application/octet-stream', sizeBytes: 10n, providerId: null, contentId: null }]
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AttachmentChips attachments={attachments} digId={m.digId} messageId={m.id} showType disposition={disposition} reason={reason} />
    </QueryClientProvider>,
  )
  return { m, first: m.attachments[0] }
}

describe('attachment chips', () => {
  it('offers Open, Quick Look and Save for a fetchable attachment, and says why one without an id cannot be fetched', () => {
    const { first } = setup()
    expect(screen.getByRole('button', { name: `Open ${first.filename}` })).not.toHaveProperty('ariaDisabled', 'true')
    expect(screen.getByRole('button', { name: `Quick Look ${first.filename}` })).toBeTruthy()
    expect(screen.getByRole('button', { name: `Save ${first.filename}…` })).toBeTruthy()
    const dead = screen.getByRole('button', { name: 'Open no-id.bin' })
    expect(dead.getAttribute('aria-disabled')).toBe('true')
    expect(dead.getAttribute('title')).toMatch(/no id/)
    expect(dead.textContent).toMatch(/cannot be fetched/)
    expect(screen.queryByRole('button', { name: 'Save no-id.bin…' })).toBeNull()
  })

  it('shows progress on the first open, then opens the cached file at once', async () => {
    const { m, first } = setup()
    const open = screen.getByRole('button', { name: `Open ${first.filename}` })
    fireEvent.click(open)
    expect(await screen.findByRole('progressbar')).toBeTruthy()
    await waitFor(() => expect(mockState().attachmentOpens).toHaveLength(1))
    expect(mockState().attachmentOpens[0]).toContain(`/${m.digId}/${m.id}/${first.providerId}/${first.filename}`)
    expect(screen.queryByRole('progressbar')).toBeNull()
    fireEvent.click(open)
    await waitFor(() => expect(mockState().attachmentOpens).toHaveLength(2))
    expect(mockState().fetchedAttachments.size).toBe(1)
  })

  it('Quick Looks on space while the chip is focused, without opening', async () => {
    const { first } = setup()
    const open = screen.getByRole('button', { name: `Open ${first.filename}` })
    open.focus()
    fireEvent.keyDown(open, { key: ' ' })
    fireEvent.keyUp(open, { key: ' ' })
    await waitFor(() => expect(mockState().quickLooks).toHaveLength(1))
    expect(mockState().attachmentOpens).toHaveLength(0)
  })

  it('asks before Open from Contamination, naming the disposition and the reason, and Save does not ask', async () => {
    const { first } = setup({ kind: 'contamination' }, 'phishing')
    fireEvent.click(screen.getByRole('button', { name: `Open ${first.filename}` }))
    const dialog = await screen.findByRole('dialog')
    expect(dialog.textContent).toContain(`Riddle decided this message is Contamination (phishing). Open ${first.filename} anyway?`)
    expect(mockState().attachmentOpens).toHaveLength(0)
    fireEvent.click(within(dialog).getByRole('button', { name: 'Open anyway' }))
    await waitFor(() => expect(mockState().attachmentOpens).toHaveLength(1))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

    fireEvent.click(screen.getByRole('button', { name: `Save ${first.filename}…` }))
    await waitFor(() => expect(mockState().attachmentSaves).toHaveLength(1))
    expect(mockState().attachmentSaves[0].to).toBe(`${MOCK_DOWNLOADS}/${first.filename}`)
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('saves every fetchable attachment into one folder', async () => {
    const { m } = setup()
    fireEvent.click(screen.getByRole('button', { name: 'Save all…' }))
    await waitFor(() => expect(mockState().attachmentSaves).toHaveLength(m.attachments.length))
    expect(mockState().attachmentSaves.every((s) => s.to.startsWith(`${MOCK_DOWNLOADS}/`))).toBe(true)
  })
})
