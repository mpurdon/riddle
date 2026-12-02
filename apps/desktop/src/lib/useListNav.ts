/**
 * Keyboard row navigation shared by every list: j/k (or the arrows) move,
 * Home/End jump, Enter opens, x selects. The selected row is kept in view.
 * `onCursor` fires when the cursor lands on a row, which is how a list
 * with a preview pane shows the row without opening it.
 *
 * The cursor follows its row, not its position. It was an index, so new
 * mail arriving at the top moved the Inbox cursor onto another message, and
 * a Know Find closing as read when the person moved on to the next one
 * pulled the cursor one further (2 Dec 2026). When the row itself leaves,
 * the cursor stays where it was and the next row takes it, as before.
 */
import { useCallback, useEffect, useRef, useState } from 'react'
import { useShortcuts } from './useShortcuts'

export function useListNav<T extends { id: string }>(
  items: T[],
  opts: { onOpen?: (item: T) => void; onCursor?: (item: T) => void; enabled?: boolean; multi?: boolean } = {},
) {
  const [cursor, setCursorIndex] = useState(0)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const itemsRef = useRef(items)
  itemsRef.current = items
  const optsRef = useRef(opts)
  optsRef.current = opts
  const cursorRef = useRef(cursor)
  cursorRef.current = cursor
  /** The id of the row under the cursor, as of the last time the person moved it or the list changed. */
  const rowRef = useRef<string | null>(items[0]?.id ?? null)
  const setCursor = useCallback((i: number) => {
    rowRef.current = itemsRef.current[i]?.id ?? null
    setCursorIndex(i)
  }, [])
  useEffect(() => {
    const id = rowRef.current
    const at = id === null ? -1 : items.findIndex((it) => it.id === id)
    if (at >= 0) {
      if (at !== cursorRef.current) setCursorIndex(at)
      return
    }
    // The row left (or there was none): the cursor keeps its place and the row now there takes it.
    const c = Math.max(0, Math.min(cursorRef.current, items.length - 1))
    if (c !== cursorRef.current) setCursorIndex(c)
    rowRef.current = items[c]?.id ?? null
  }, [items])
  const current = items[cursor] ?? null
  const toggle = useCallback((id: string) => {
    setSelected((s) => {
      const n = new Set(s)
      if (n.has(id)) n.delete(id)
      else n.add(id)
      return n
    })
  }, [])
  const clear = useCallback(() => setSelected(new Set()), [])
  /** What a verb acts on: the checked rows, else the cursor row. Four pages had each written this. */
  const targets = (): T[] => (selected.size ? items.filter((i) => selected.has(i.id)) : current ? [current] : [])
  const moveTo = useCallback((next: number) => {
    const list = itemsRef.current
    const c = Math.max(0, Math.min(list.length - 1, next))
    setCursor(c)
    const it = list[c]
    if (it) optsRef.current.onCursor?.(it)
  }, [setCursor])
  useShortcuts(
    'list',
    {
      next: () => moveTo(cursorRef.current + 1),
      prev: () => moveTo(cursorRef.current - 1),
      first: () => moveTo(0),
      last: () => moveTo(itemsRef.current.length - 1),
      open: () => {
        const it = itemsRef.current[cursorRef.current]
        if (it) optsRef.current.onOpen?.(it)
      },
      select: () => {
        const it = itemsRef.current[cursorRef.current]
        if (it && optsRef.current.multi !== false) toggle(it.id)
      },
      select_all: () => {
        if (optsRef.current.multi === false) return
        setSelected((s) => (s.size === itemsRef.current.length ? new Set() : new Set(itemsRef.current.map((i) => i.id))))
      },
    },
    opts.enabled ?? true,
  )
  useEffect(() => {
    const el = document.querySelector<HTMLElement>(`[data-row-index="${cursor}"]`)
    el?.scrollIntoView({ block: 'nearest' })
  }, [cursor])
  return { cursor, setCursor, moveTo, current, selected, toggle, clear, setSelected, targets }
}
