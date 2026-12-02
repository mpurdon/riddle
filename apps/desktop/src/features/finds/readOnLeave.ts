/**
 * The Finds pane shows a Find's mail in full, so looking at a Find is
 * reading it. It never marked anything read, though, and the person met
 * the same message bold again in the Inbox (2 Dec 2026). Now the mail a
 * Find showed is marked read when the person moves on from it, after the
 * same dwell the Inbox uses (`compose.markReadAfter`), so a held j/k
 * through the list reads nothing.
 *
 * On leaving rather than after the dwell: reading every message of a Know
 * Find closes it (`riddle_app::find_reading`), and a Find closing while it
 * is on screen would leave the list and pull the pane onto the next one in
 * the middle of reading. Leaving is the moment the person has finished.
 *
 * A Find that a key closed while it was shown (resolve, dismiss) is left
 * alone: closing it read its mail already.
 */
import { useEffect, useRef } from 'react'
import type { Find } from '@/bindings/Find'
import type { Message } from '@/bindings/Message'
import { dwellMs, markReadAfterOf, useFindsDoneToast } from '@/features/messages/markRead'
import { useSettings } from '@/lib/queries'
import { useAction } from '@/lib/useAction'

export type ReadTargets = [digId: string, messageIds: string[]][]

const isOpen = (f: Pick<Find, 'status'>) => f.status === 'open' || f.status === 'snoozed'
const unread = (m: Pick<Message, 'labels'>) => m.labels.includes('UNREAD')

/**
 * What to mark read on leaving: the Find's messages that were loaded and are
 * unread, and the message shown when it is not one of them. An open Know
 * Find whose mail is all read already (read on the phone, say) names its
 * messages anyway, since the read is what closes it. Messages the pane did
 * not load were not shown, so they are not marked.
 */
export function readTargets(find: Pick<Find, 'status' | 'findType' | 'sources'>, messages: readonly Message[], lead: Message | undefined): ReadTargets {
  const loaded = new Map(messages.map((m) => [m.id, m]))
  const sources = find.sources.flatMap((s) => {
    const m = loaded.get(s.messageId)
    return m ? [m] : []
  })
  const shown = [...sources]
  if (lead && !shown.some((m) => m.id === lead.id)) shown.push(lead)
  let picked = shown.filter(unread)
  if (!picked.length && find.findType === 'know' && isOpen(find)) picked = sources
  const byDig = new Map<string, string[]>()
  for (const m of picked) byDig.set(m.digId, [...(byDig.get(m.digId) ?? []), m.id])
  return [...byDig.entries()]
}

interface Visit {
  id: string
  since: number
  openAtStart: boolean
  open: boolean
  targets: ReadTargets
}

/** Mark the shown mail read when the cursor leaves this Find or the pane goes. */
export function useReadOnLeave(find: Find, targets: ReadTargets): void {
  const settings = useSettings()
  const { run } = useAction()
  const findsDone = useFindsDoneToast()
  // Refs, so the cleanup that runs on leaving sees the latest of each.
  const delay = useRef<number | null>(null)
  delay.current = dwellMs(markReadAfterOf(settings.data))
  const act = useRef({ run, findsDone })
  act.current = { run, findsDone }
  const visit = useRef<Visit | null>(null)

  useEffect(() => {
    const v: Visit = { id: find.id, since: Date.now(), openAtStart: isOpen(find), open: isOpen(find), targets: [] }
    visit.current = v
    return () => {
      const wait = delay.current
      if (wait === null || Date.now() - v.since < wait) return
      if (v.openAtStart && !v.open) return
      const { run, findsDone } = act.current
      for (const [digId, messageIds] of v.targets) {
        if (!messageIds.length) continue
        void run('mark_read', { digId, messageIds }, { digId, successToast: false, offerUndo: false, toastErrors: false })
          .then(findsDone)
          .catch(() => {})
      }
    }
    // One visit per Find: the status and the targets are kept current below.
  }, [find.id]) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const v = visit.current
    if (!v || v.id !== find.id) return
    v.open = isOpen(find)
    v.targets = targets
  })
}
