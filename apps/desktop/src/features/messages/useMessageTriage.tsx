/**
 * The triage a message list shares: open a row on its own page with the
 * list behind it, act on the checked rows or the cursor row (Archive,
 * Spoil, Stratum, Snooze, Follow up, Contamination), and show Why? in the
 * pane or on the page. The Inbox and the Priority inbox had each grown a
 * copy of the handlers, the toolbar and the overlays, and the copies had
 * drifted: the Inbox gained Follow up and Priority did not. The hook holds
 * the state and the handlers; `MessageToolbar`, `MessageOverlays` and
 * `TriageError` render them. The page binds the keys itself from
 * `shortcuts`, since the Inbox binds a different set while it is the
 * Shadow review.
 */
import { useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { Archive, Check, Clock, Ellipsis, Flag, Layers, Mail, MailOpen, PackageX, Star, StarOff, Trash2 } from 'lucide-react'
import type { MessageSummary } from '@/bindings/MessageSummary'
import { fmtBy, plural } from '@/lib/format'
import { followUpArgs } from '@/lib/selectors'
import { keyHint } from '@/lib/shortcuts'
import { useAction } from '@/lib/useAction'
import { useListNav } from '@/lib/useListNav'
import type { Handlers } from '@/lib/useShortcuts'
import { messageRoute, openMessageWindow, printMessage } from '@/lib/window'
import { Button } from '@/components/ui/Button'
import { Menu } from '@/components/ui/Menu'
import { Note } from '@/components/ui/Note'
import { ActionHelpButton } from '@/components/ActionHelp'
import { FollowUpMenu, SnoozeMenu, StrataPicker } from '@/components/Bits'
import { FollowUpOverlay, SnoozeOverlay } from '@/components/OverlayList'
import { outcomeOf, targetLabel } from '@/features/finds/model'
import { useBulkRun } from '@/features/finds/useBulkRun'
import { isStarred, isUnread } from './MessageList'
import { scrollToPreviewWhy } from './MessagePreview'
import { openFromList } from './queue'
import { runPerDig } from './runPerDig'

/** Every target is read, so the verb on offer is Unread; every one starred, so it is Unstar. An empty target set reads as neither. */
export const allRead = (ms: MessageSummary[]): boolean => ms.length > 0 && ms.every((m) => !isUnread(m))
export const allStarred = (ms: MessageSummary[]): boolean => ms.length > 0 && ms.every(isStarred)

export type MessageTriage = ReturnType<typeof useMessageTriage>

export function useMessageTriage(items: MessageSummary[]) {
  const nav = useNavigate()
  const actions = useAction()
  /** Open the full page, carrying the list so n/p work there. */
  const open = (m: MessageSummary, suffix = '') => openFromList(nav, items, m, suffix)
  const list = useListNav(items, { onOpen: (m) => open(m) })
  const { targets } = list
  /** One message verb over the targets, split by account; the selection clears once it has run. */
  const bulk = async (action: string, extra: Record<string, unknown> = {}) => {
    const ms = targets()
    if (!ms.length) return
    await runPerDig(actions, ms, action, extra)
    list.clear()
  }
  const [strataOpen, setStrataOpen] = useState(false)
  const [snoozeOpen, setSnoozeOpen] = useState(false)
  const [followUpOpen, setFollowUpOpen] = useState(false)
  const { runBulk, bulkError } = useBulkRun(list)
  /** Follow up by a date: one message runs as itself, with its toast and Undo; several run side by side with one toast. */
  const followUp = (ms: MessageSummary[], dueAt: string | null) =>
    runBulk(ms, {
      action: 'set_disposition',
      args: (m) => followUpArgs(m.digId, m.id, dueAt),
      digId: (m) => m.digId,
      outcome: (done, failed) => outcomeOf(`${failed ? `Marked ${done} of ${done + failed}` : `Marked ${plural(done, 'message')}`} for follow-up${dueAt ? ` by ${fmtBy(dueAt)}` : ''}`, failed, 'under the header'),
      failure: (failed, total) => `${failed} of ${total} could not be marked for follow-up.`,
    })
  /**
   * `e`, Done. A message that belongs to an open Find has the Find resolved,
   * which also marks its mail read; the rest are archived as before. In the
   * Inbox `e` used to archive a Find's message, which recorded it as Filed
   * (a correction against the rule) and left the Find open in Finds.
   */
  const done = async () => {
    const ms = targets()
    if (!ms.length) return
    const finds = [...new Map(ms.flatMap((m) => (m.findId ? [[m.findId, m] as const] : []))).values()]
    const rest = ms.filter((m) => !m.findId)
    await Promise.all([
      finds.length
        ? runBulk(finds, {
            action: 'resolve_find',
            args: (m) => ({ findId: m.findId }),
            digId: (m) => m.digId,
            outcome: (n, failed) => outcomeOf(failed ? `Resolved ${n} of ${n + failed} Finds` : `Resolved ${plural(n, 'Find')}; their mail is read`, failed, 'under the header'),
            failure: (failed, total) => `${failed} of ${total} Finds could not be resolved; they are still open.`,
          })
        : null,
      rest.length ? runPerDig(actions, rest, 'archive_messages') : null,
    ])
    list.clear()
  }
  const showWhy = () => scrollToPreviewWhy(() => list.current && open(list.current, '#why'))
  /** "Archive (cursor)" or "Archive 3 selected": the button says what it acts on. */
  const name = (verb: string) => targetLabel(verb, list.selected.size, true)
  /** ⇧S: star the targets, or unstar them when every one is starred already. */
  const star = () => bulk('star_messages', { starred: !allStarred(targets()) })
  const shortcuts: Handlers = {
    archive: () => void done(),
    spoil: () => void bulk('move_to_spoil'),
    contamination: () => void bulk('mark_contamination'),
    label: () => targets().length && setStrataOpen(true),
    snooze_message: () => targets().length && setSnoozeOpen(true),
    follow_up: () => targets().length && setFollowUpOpen(true),
    reply: () => list.current && open(list.current, '?reply=1'),
    reply_all: () => list.current && open(list.current, '?reply=all'),
    forward: () => list.current && open(list.current, '?forward=1'),
    mark_read: () => void bulk('mark_read'),
    mark_unread: () => void bulk('mark_unread'),
    star: () => void star(),
    trash: () => void bulk('move_to_trash'),
    why_message: showWhy,
    // ⌘P prints the preview pane's frame (the page, when the pane is not shown); ⌘O opens the cursor row in its own window.
    print: () => printMessage(document.querySelector('[aria-label="Preview"]') ?? document),
    open_window: () => {
      const m = list.current
      if (!m) return
      void openMessageWindow(m.digId, m.id, m.subject || '(no subject)').then((how) => {
        if (how === 'here') nav(messageRoute(m.digId, m.id))
      })
    },
  }
  return {
    list,
    open,
    targets,
    bulk,
    done,
    star,
    followUp,
    showWhy,
    name,
    bulkError,
    shortcuts,
    overlays: { strataOpen, setStrataOpen, snoozeOpen, setSnoozeOpen, followUpOpen, setFollowUpOpen },
  }
}

/**
 * The header's verbs, each naming its target. The page shows it only while
 * there is a cursor row or a selection. Read/Unread and Star/Unstar are one
 * button each that flips by the targets' state; Trash owns the bin icon,
 * so Spoil (Riddle's own place, nothing deleted) took a crate instead.
 * Report spam is deliberate, not a reflex: it lives under the overflow
 * menu and in the palette, with no key.
 */
export function MessageToolbar({ triage: t, digId }: { triage: MessageTriage; digId: string | null }) {
  const ms = t.targets()
  const read = allRead(ms)
  const starred = allStarred(ms)
  // With a Find among the targets, `e` is Done and Archive is a click away; without one, `e` archives.
  const finds = ms.filter((m) => m.findId).length
  return (
    <>
      {finds ? (
        <Button size="sm" variant="primary" icon={<Check />} onClick={() => void t.done()} title={`Done: resolve the open Find and mark its mail read${finds < ms.length ? '; the rest are archived' : ''} (${keyHint('archive')})`}>
          {t.name('Done')}
        </Button>
      ) : null}
      <Button size="sm" icon={<Archive />} onClick={() => void t.bulk('archive_messages')} title={finds ? 'Archive: record as Filed; the Find stays open' : `Archive: record as Filed (${keyHint('archive')})`}>
        {t.name('Archive')}
      </Button>
      <Button size="sm" icon={<PackageX />} onClick={() => void t.bulk('move_to_spoil')} title={`Move to Spoil (${keyHint('spoil')})`}>
        {t.name('Spoil')}
      </Button>
      <Button size="sm" icon={read ? <Mail /> : <MailOpen />} onClick={() => void t.bulk(read ? 'mark_unread' : 'mark_read')} title={read ? `Mark as unread (${keyHint('mark_unread')})` : `Mark as read (${keyHint('mark_read')})`}>
        {t.name(read ? 'Unread' : 'Read')}
      </Button>
      <Button size="sm" icon={starred ? <StarOff /> : <Star />} onClick={() => void t.star()} title={`${starred ? 'Unstar' : 'Star'}: Gmail's star; the Priority inbox picks starred mail up (${keyHint('star')})`}>
        {t.name(starred ? 'Unstar' : 'Star')}
      </Button>
      <Button size="sm" icon={<Trash2 />} onClick={() => void t.bulk('move_to_trash')} title={`Move to Gmail's Trash; Undo puts it back (${keyHint('trash')})`}>
        {t.name('Trash')}
      </Button>
      <Button size="sm" icon={<Layers />} onClick={() => t.overlays.setStrataOpen(true)} title={`Add a Stratum (${keyHint('label')})`}>
        {t.name('Stratum')}
      </Button>
      <SnoozeMenu
        onPick={(until) => void t.bulk('snooze_messages', { until })}
        trigger={
          <Button size="sm" icon={<Clock />} title={`Snooze (${keyHint('snooze_message')})`}>
            {t.name('Snooze')}
          </Button>
        }
      />
      <FollowUpMenu
        label={t.name('Follow up by')}
        onPick={(dueAt) => void t.followUp(t.targets(), dueAt)}
        trigger={
          <Button size="sm" icon={<Flag />} title={`Follow up by a date: a Find until a reply arrives (${keyHint('follow_up')})`}>
            {t.name('Follow up')}
          </Button>
        }
      />
      <Button size="sm" variant="danger" onClick={() => void t.bulk('mark_contamination')} title={`Mark as Contamination (${keyHint('contamination')})`}>
        {t.name('Contamination')}
      </Button>
      <Menu
        label="More"
        align="end"
        items={[{ label: t.name('Report spam'), danger: true, onSelect: () => void t.bulk('report_spam') }]}
        trigger={<Button size="sm" variant="ghost" icon={<Ellipsis />} title="More: report spam (marks it Contamination and tells Gmail)" aria-label="More actions" />}
      />
      <ActionHelpButton group="message" digId={digId} />
    </>
  )
}

/** The failure line under the header after a Follow up ran over several rows; the toast says to look here. */
export function TriageError({ triage: t }: { triage: MessageTriage }) {
  return t.bulkError ? (
    <Note tone="bad" className="mx-5 mt-2">
      {t.bulkError}
    </Note>
  ) : null
}

/** The keyboard pickers (s, ⇧F) and the Stratum dialog (l), over the page. */
export function MessageOverlays({ triage: t }: { triage: MessageTriage }) {
  const o = t.overlays
  return (
    <>
      {o.snoozeOpen ? (
        <SnoozeOverlay
          onPick={(until) => {
            o.setSnoozeOpen(false)
            void t.bulk('snooze_messages', { until })
          }}
          onClose={() => o.setSnoozeOpen(false)}
        />
      ) : null}
      {o.followUpOpen ? (
        <FollowUpOverlay
          onPick={(dueAt) => {
            o.setFollowUpOpen(false)
            void t.followUp(t.targets(), dueAt)
          }}
          onClose={() => o.setFollowUpOpen(false)}
        />
      ) : null}
      <StrataPicker open={o.strataOpen} onClose={() => o.setStrataOpen(false)} onPick={(names) => void t.bulk('label_messages', { strata: names })} />
    </>
  )
}
