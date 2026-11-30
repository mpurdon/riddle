/**
 * The chip field: a typed address becomes a chip on comma or Tab, text
 * without an address stays marked, a suggestion is picked with Enter and
 * a warned one keeps its warning on the chip.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import type { Address } from '@/bindings/Address'
import { registerMocks, resetMockState } from '@/lib/mocks'
import { RecipientField } from './RecipientField'

afterEach(() => cleanup())

function Harness({ onChange }: { onChange: (v: Address[]) => void }) {
  const [value, setValue] = useState<Address[]>([])
  return (
    <RecipientField
      label="To"
      value={value}
      digId="dig_work"
      onChange={(v) => {
        setValue(v)
        onChange(v)
      }}
    />
  )
}

function mount() {
  resetMockState()
  registerMocks()
  const changes: Address[][] = []
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={qc}>
      <Harness onChange={(v) => changes.push(v)} />
    </QueryClientProvider>,
  )
  return { changes, input: screen.getByRole('combobox', { name: 'To' }) as HTMLInputElement }
}

describe('the recipient field', () => {
  it('commits a typed address on comma and on Tab, and keeps text without an @ as marked text', async () => {
    const { changes, input } = mount()
    fireEvent.change(input, { target: { value: 'Priya Raman <priya@northwind.example>' } })
    fireEvent.keyDown(input, { key: ',' })
    await waitFor(() => expect(changes.at(-1)).toEqual([{ email: 'priya@northwind.example', name: 'Priya Raman' }]))
    expect(input.value).toBe('')
    fireEvent.change(input, { target: { value: 'jamie@northwind.example' } })
    fireEvent.keyDown(input, { key: 'Tab' })
    await waitFor(() => expect(changes.at(-1)).toHaveLength(2))
    expect(screen.getByRole('button', { name: 'Remove jamie@northwind.example' })).toBeTruthy()
    fireEvent.change(input, { target: { value: 'not an address' } })
    fireEvent.keyDown(input, { key: ',' })
    expect(input.value).toBe('not an address')
    expect(input.getAttribute('aria-invalid')).toBe('true')
    expect(input.title).toMatch(/needs an @/)
    expect(changes.at(-1)).toHaveLength(2)
    // Backspace on an empty field edits the last chip.
    fireEvent.change(input, { target: { value: '' } })
    fireEvent.keyDown(input, { key: 'Backspace' })
    await waitFor(() => expect(changes.at(-1)).toHaveLength(1))
    expect(input.value).toBe('jamie@northwind.example')
  })

  it('offers suggestions with a gloss while typing and picks the highlighted one on Enter', async () => {
    const { changes, input } = mount()
    fireEvent.change(input, { target: { value: 'priya' } })
    const option = await screen.findByRole('option', { name: /Priya Raman/ })
    expect(option.textContent).toMatch(/priya@northwind\.example/)
    expect(option.textContent).toMatch(/wrote to them|never written to/)
    fireEvent.keyDown(input, { key: 'ArrowDown' })
    fireEvent.keyDown(input, { key: 'ArrowUp' })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitFor(() => expect(changes.at(-1)?.[0].email).toBe('priya@northwind.example'))
    expect(input.value).toBe('')
    expect(screen.queryByRole('listbox')).toBeNull()
  })
})
