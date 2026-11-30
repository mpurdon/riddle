/**
 * The Outbox (docs/DAILY_DRIVER_PLAN.md §8): every draft waiting for its
 * send time, across accounts, soonest first. Each row says what it is,
 * who it goes to and when it goes. Open cancels the send and reopens the
 * composer on the draft, as the plan says; Cancel send leaves the draft
 * among the drafts without opening it. Both go through `cancel_send`,
 * whose Undo schedules the send again for the same time.
 */
import { Clock, PencilLine, Send, X } from 'lucide-react'
import type { Draft } from '@/bindings/Draft'
import { fmtAddresses } from '@/lib/format'
import { attachmentsLine, fmtSendAt } from '@/lib/outgoing'
import { useDigContext, useScheduled } from '@/lib/queries'
import { useComposer } from '@/lib/stores'
import { useAction } from '@/lib/useAction'
import { Button } from '@/components/ui/Button'
import { EmptyState } from '@/components/ui/EmptyState'
import { ErrorCard } from '@/components/ErrorCard'

export function OutboxList() {
  const scheduled = useScheduled()
  const { digName } = useDigContext()
  const { run } = useAction()
  const show = useComposer((s) => s.show)
  const cancel = (d: Draft) => run<{ draftId: string }>('cancel_send', { digId: d.digId, draftId: d.id }, { digId: d.digId })
  const open = async (d: Draft) => {
    const out = await cancel(d)
    if (!out) return
    show({ digId: d.digId, draft: { ...d, sendAt: null, sending: false }, mode: 'edit' })
  }
  if (scheduled.error) return <ErrorCard error={scheduled.error} onRetry={() => scheduled.refetch()} />
  const rows = scheduled.data ?? []
  if (!rows.length) return <EmptyState icon={<Send />} title="Nothing waiting to send." body="A message sent with the undo-send delay or with Send later waits here until its time." />
  return (
    <ul className="flex flex-col" aria-label="Outbox">
      {rows.map((d) => {
        const files = attachmentsLine(d.attachments)
        return (
          <li key={d.id} className="flex items-center gap-3 border-b border-line/60 px-5 py-2">
            <Clock className="size-4 shrink-0 text-clay" aria-hidden />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="truncate text-sm font-medium selectable">{d.subject || '(no subject)'}</span>
                <span className="shrink-0 text-xs text-clay">{digName(d.digId)}</span>
              </div>
              <div className="truncate text-xs text-ink-2 selectable">
                To {fmtAddresses([...d.to, ...d.cc, ...d.bcc]) || 'nobody'}
                {files ? ` · ${files}` : ''}
              </div>
            </div>
            <span className="shrink-0 text-xs text-ink-2" title={d.sendAt ? new Date(d.sendAt).toLocaleString() : undefined}>
              {d.sendAt ? `Sends ${fmtSendAt(d.sendAt)}` : 'Sending…'}
            </span>
            <Button size="sm" icon={<PencilLine />} onClick={() => void open(d)} title="Cancel the send and open the draft in the composer">
              Open
            </Button>
            <Button size="sm" variant="ghost" icon={<X />} onClick={() => void cancel(d)} title="Cancel the send; the draft stays among your drafts (Undo in the toast schedules it again)">
              Cancel send
            </Button>
          </li>
        )
      })}
    </ul>
  )
}
