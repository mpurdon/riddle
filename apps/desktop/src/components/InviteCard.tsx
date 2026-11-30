/**
 * The invite card (docs/DAILY_DRIVER_PLAN.md §10): above the body of a
 * message that carries a `text/calendar` part, what the invitation says
 * in one glance: the title, when (local time), where, who organised it,
 * your answer so far, and how many are invited. Parsed in Rust
 * (`parse_invite`); a part Rust cannot read gives no card. Open in
 * Calendar fetches the `.ics` into the attachment cache and opens it with
 * the default app, which on a Mac is Calendar. Accept, Tentative and
 * Decline are iMIP replies and come later (Decision 6).
 */
import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { CalendarDays, ExternalLink, MapPin } from 'lucide-react'
import type { AttachmentMeta } from '@/bindings/AttachmentMeta'
import { fetchAttachment, openAttachment, parseInvite, qk } from '@/lib/api'
import { fmtAddress, plural } from '@/lib/format'
import { toRiddleError } from '@/lib/ipc'
import { toast } from '@/lib/stores'
import type { Invite } from '@/lib/types'
import { Button } from './ui/Button'
import { Chip } from './ui/Chip'

/** The calendar part, when the message has one. */
export const calendarPart = (attachments: AttachmentMeta[]): AttachmentMeta | undefined => attachments.find((a) => a.mimeType.toLowerCase().startsWith('text/calendar'))

const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate()

/** "Tue 3 Nov, 09:00–09:30", "Tue 3 Nov (all day)", or "Tue 3 Nov, 09:00 – Wed 4 Nov, 17:00" across days. */
export function fmtInviteWhen(invite: Pick<Invite, 'startsAt' | 'endsAt' | 'allDay'>): string | null {
  if (!invite.startsAt) return null
  const start = new Date(invite.startsAt)
  if (Number.isNaN(start.getTime())) return null
  const day = (d: Date) => d.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' })
  const time = (d: Date) => d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })
  if (invite.allDay) return `${day(start)} (all day)`
  const end = invite.endsAt ? new Date(invite.endsAt) : null
  if (!end || Number.isNaN(end.getTime())) return `${day(start)}, ${time(start)}`
  if (sameDay(start, end)) return `${day(start)}, ${time(start)}–${time(end)}`
  return `${day(start)}, ${time(start)} – ${day(end)}, ${time(end)}`
}

const STATUS: Record<string, { label: string; tone: 'ok' | 'warn' | 'bad' | 'neutral' }> = {
  ACCEPTED: { label: 'You accepted', tone: 'ok' },
  TENTATIVE: { label: 'You said maybe', tone: 'warn' },
  DECLINED: { label: 'You declined', tone: 'bad' },
  'NEEDS-ACTION': { label: 'Not answered yet', tone: 'neutral' },
}

const METHOD: Record<string, string> = { CANCEL: 'Cancelled', REPLY: 'A reply to your invitation', PUBLISH: 'Event' }

export function InviteCard({ digId, messageId, attachments, className }: { digId: string; messageId: string; attachments: AttachmentMeta[]; className?: string }) {
  const part = calendarPart(attachments)
  const invite = useQuery({ queryKey: qk.invite(digId, messageId), queryFn: () => parseInvite(digId, messageId), enabled: !!part, staleTime: Infinity, retry: false })
  const qc = useQueryClient()
  const [opening, setOpening] = useState(false)
  if (!part || !invite.data) return null
  const inv = invite.data
  const when = fmtInviteWhen(inv)
  const status = inv.myStatus ? STATUS[inv.myStatus.toUpperCase()] : null
  const method = inv.method ? METHOD[inv.method.toUpperCase()] : null
  const openInCalendar = async () => {
    if (!part.providerId) {
      toast('Gmail gave the calendar part no id, so it cannot be fetched', { kind: 'warn' })
      return
    }
    setOpening(true)
    try {
      const key = qk.attachment(digId, messageId, part.providerId)
      const file = await qc.fetchQuery({ queryKey: key, queryFn: () => fetchAttachment(digId, messageId, part.providerId!), staleTime: Infinity, retry: false })
      await openAttachment(file.path)
    } catch (e) {
      const err = toRiddleError(e)
      toast('Could not open the invitation', { kind: 'error', body: err.kind === 'not_found' ? 'No longer in Gmail' : err.message })
    } finally {
      setOpening(false)
    }
  }
  return (
    <section aria-label="Calendar invitation" className={className ?? 'mb-3 rounded-md border border-line bg-sand/50 px-3 py-2 text-sm'}>
      <div className="flex flex-wrap items-start gap-3">
        <CalendarDays className="mt-0.5 size-4 shrink-0 text-ochre" aria-hidden />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-semibold selectable">{inv.summary || '(untitled event)'}</span>
            {method ? <Chip tone={inv.method?.toUpperCase() === 'CANCEL' ? 'bad' : 'neutral'}>{method}</Chip> : null}
            {status ? <Chip tone={status.tone}>{status.label}</Chip> : null}
          </div>
          <dl className="mt-1 grid grid-cols-[4.5rem_1fr] gap-x-2 gap-y-0.5 text-xs text-ink-2">
            <dt className="text-clay">When</dt>
            <dd className="selectable">{when ?? 'No time given'}</dd>
            {inv.location ? (
              <>
                <dt className="text-clay">Where</dt>
                <dd className="flex items-center gap-1 selectable">
                  <MapPin className="size-3 shrink-0 text-clay" aria-hidden />
                  {inv.location}
                </dd>
              </>
            ) : null}
            {inv.organizer ? (
              <>
                <dt className="text-clay">Organiser</dt>
                <dd className="selectable">{fmtAddress(inv.organizer)}</dd>
              </>
            ) : null}
            {inv.attendees.length ? (
              <>
                <dt className="text-clay">Invited</dt>
                <dd title={inv.attendees.map(fmtAddress).join(', ')}>{plural(inv.attendees.length, 'person', 'people')}</dd>
              </>
            ) : null}
          </dl>
        </div>
        <Button size="sm" icon={<ExternalLink />} busy={opening} busyLabel="Opening…" onClick={() => void openInCalendar()} title="Fetch the .ics and open it with your calendar app">
          Open in Calendar
        </Button>
      </div>
    </section>
  )
}
