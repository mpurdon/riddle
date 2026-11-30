/**
 * A To/Cc/Bcc field (docs/DAILY_DRIVER_PLAN.md §7): chips for the
 * addresses chosen, suggestions from `suggest_recipients` (ranked in Rust
 * over People) while typing, arrows and Enter to pick, comma, Tab or blur
 * to commit a typed address, Backspace on an empty field to edit the last
 * chip. A typed address without an `@` stays as text with a red ring and
 * the reason in its title rather than becoming a chip that cannot be sent
 * to. A suggestion that carries a warning (failed authentication, marked
 * Contamination) is still offered, with the warning on the chip.
 */
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, X } from 'lucide-react'
import type { Address } from '@/bindings/Address'
import type { Recipient } from '@/bindings/Recipient'
import { qk, suggestRecipients } from '@/lib/api'
import { isValidEmail, parseAddress, sameAddress } from '@/lib/compose'
import { cx, fmtAddress } from '@/lib/format'
import { Chip } from '@/components/ui/Chip'

const DEBOUNCE_MS = 150

export interface RecipientFieldProps {
  label: string
  value: Address[]
  onChange: (next: Address[]) => void
  /** The composer's account: suggestions come from its correspondents. */
  digId: string | null
  autoFocus?: boolean
  /** Rendered after the input, inside the field ("Cc Bcc"). */
  trailing?: ReactNode
  /** Warnings for chips already present, by address, so a warned suggestion keeps its badge. */
  className?: string
}

function useDebounced(value: string, ms: number): string {
  const [v, setV] = useState(value)
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms)
    return () => clearTimeout(t)
  }, [value, ms])
  return v
}

export function RecipientField({ label, value, onChange, digId, autoFocus, trailing, className }: RecipientFieldProps) {
  const [text, setText] = useState('')
  const [highlight, setHighlight] = useState(-1)
  const [open, setOpen] = useState(false)
  const [warnings, setWarnings] = useState<Record<string, string>>({})
  const inputRef = useRef<HTMLInputElement>(null)
  const listId = useId()
  const q = useDebounced(text.trim(), DEBOUNCE_MS)
  const suggestions = useQuery({
    queryKey: qk.recipients(digId, q),
    queryFn: () => suggestRecipients(q, digId, 8),
    enabled: q.length > 0,
    staleTime: 60_000,
  })
  const items = (q && suggestions.data ? suggestions.data : []).filter((r) => !value.some((a) => sameAddress(a.email, r.email)))
  const invalid = text.trim() !== '' && !isValidEmail(parseAddress(text)?.email ?? '')
  const showList = open && q.length > 0 && items.length > 0

  useEffect(() => {
    setHighlight(items.length ? 0 : -1)
    // The list changes with the data, not with every keystroke's render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [suggestions.data, q])

  const add = (a: Address, warning?: string) => {
    if (value.some((x) => sameAddress(x.email, a.email))) return
    onChange([...value, a])
    if (warning) setWarnings((w) => ({ ...w, [a.email.toLowerCase()]: warning }))
  }
  const pick = (r: Recipient) => {
    add({ email: r.email, name: r.name }, r.warning)
    setText('')
    setOpen(false)
  }
  /** A typed address becomes a chip; text that is not an address stays, marked, and the caller is told nothing. */
  const commitText = (): boolean => {
    const a = parseAddress(text)
    if (!a) return text.trim() === ''
    add(a)
    setText('')
    return true
  }
  const removeAt = (i: number) => onChange(value.filter((_, k) => k !== i))
  const editLast = () => {
    const last = value[value.length - 1]
    if (!last) return
    onChange(value.slice(0, -1))
    setText(fmtAddress(last))
  }

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return
    if (e.key === 'ArrowDown' && showList) {
      e.preventDefault()
      setHighlight((h) => (h + 1) % items.length)
    } else if (e.key === 'ArrowUp' && showList) {
      e.preventDefault()
      setHighlight((h) => (h - 1 + items.length) % items.length)
    } else if (e.key === 'Enter') {
      if (showList && highlight >= 0 && items[highlight]) {
        e.preventDefault()
        pick(items[highlight])
      } else if (text.trim()) {
        e.preventDefault()
        commitText()
      }
    } else if (e.key === ',' || e.key === ';') {
      e.preventDefault()
      if (showList && highlight >= 0 && items[highlight] && text.trim() && !isValidEmail(text)) pick(items[highlight])
      else commitText()
    } else if (e.key === 'Tab') {
      // Tab commits and then moves on as usual; invalid text stays put, marked.
      if (text.trim()) commitText()
      setOpen(false)
    } else if (e.key === 'Backspace' && text === '' && value.length) {
      e.preventDefault()
      editLast()
    } else if (e.key === 'Escape' && open) {
      e.stopPropagation()
      setOpen(false)
    }
  }

  return (
    <div className={cx('relative flex items-start gap-2', className)}>
      <span className="w-12 shrink-0 pt-1.5 text-xs text-clay">{label}</span>
      <div
        className="flex min-h-8 flex-1 flex-wrap items-center gap-1 rounded-md border border-line bg-paper px-1.5 py-1 text-sm focus-within:border-ochre"
        onClick={() => inputRef.current?.focus()}
        role="group"
        aria-label={`${label} recipients`}
      >
        {value.map((a, i) => {
          const warning = warnings[a.email.toLowerCase()]
          return (
            <span key={`${a.email}-${i}`} className={cx('inline-flex max-w-full items-center gap-1 rounded-full border px-2 py-px text-xs', warning ? 'border-ochre/50 bg-ochre/10' : 'border-line bg-sand')} title={warning ? `${fmtAddress(a)}: ${warning}` : a.email}>
              {warning ? (
                <Chip tone="warn" title={warning} className="-ml-1.5 px-1">
                  <AlertTriangle className="size-3" aria-hidden />
                  <span className="sr-only">Warning: {warning}</span>
                </Chip>
              ) : null}
              <span className="truncate">{a.name ? a.name : a.email}</span>
              <button type="button" aria-label={`Remove ${a.email}`} className="rounded-full text-clay hover:text-ink" onClick={(e) => { e.stopPropagation(); removeAt(i) }}>
                <X className="size-3" />
              </button>
            </span>
          )
        })}
        <input
          ref={inputRef}
          autoFocus={autoFocus}
          value={text}
          onChange={(e) => {
            setText(e.target.value)
            setOpen(true)
          }}
          onFocus={() => setOpen(true)}
          onBlur={() => {
            // The suggestion the pointer is on takes the blur before this runs.
            setTimeout(() => {
              commitText()
              setOpen(false)
            }, 120)
          }}
          onKeyDown={onKeyDown}
          role="combobox"
          aria-label={label}
          aria-expanded={showList}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={showList && highlight >= 0 ? `${listId}-${highlight}` : undefined}
          aria-invalid={invalid || undefined}
          title={invalid ? 'Not an address: it needs an @ and a domain' : undefined}
          placeholder={value.length ? '' : 'Name or address'}
          autoComplete="off"
          spellCheck={false}
          className={cx('min-w-32 flex-1 bg-transparent px-1 py-0.5 text-sm outline-none placeholder:text-clay', invalid && 'rounded ring-1 ring-rust')}
        />
        {trailing ? <span className="ml-auto flex items-center gap-1">{trailing}</span> : null}
      </div>
      {showList ? (
        <ul id={listId} role="listbox" aria-label={`${label} suggestions`} className="absolute left-14 right-0 top-full z-40 mt-1 max-h-72 overflow-auto rounded-md border border-line bg-paper py-1 shadow-lg fade-in">
          {items.map((r, i) => (
            <li
              key={r.email}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === highlight}
              className={cx('flex cursor-default items-center gap-2 px-2 py-1 text-sm', i === highlight ? 'bg-sand' : 'hover:bg-sand/60')}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => setHighlight(i)}
              onClick={() => pick(r)}
            >
              <span className="min-w-0 flex-1">
                <span className="font-medium">{r.name ?? r.email}</span>
                {r.name ? <span className="ml-1.5 text-xs text-clay">{r.email}</span> : null}
                <span className="block truncate text-2xs text-ink-2">{r.gloss}</span>
              </span>
              {r.warning ? (
                <Chip tone="warn" title={r.warning}>
                  <AlertTriangle className="size-3" aria-hidden /> warning
                </Chip>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  )
}
