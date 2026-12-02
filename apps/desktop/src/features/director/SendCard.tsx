/**
 * The send card (docs/DAILY_DRIVER_PLAN.md §11): a pending `send_message`
 * from the Director shown as the mail will go. From, To and Cc, the
 * subject, the body with the quote collapsed and the signature visible,
 * attachments if any, and the reason approval is needed. Send confirms
 * the proposal; Edit opens the composer on the same draft and leaves the
 * proposal pending, so the composer's own Send applies it; Decline
 * dismisses it and deletes the draft when the Director wrote it (the
 * Activity row that created the draft has actor `director`), keeping a
 * draft the person started. The card says which before the click.
 */
import { useQuery } from '@tanstack/react-query'
import { AlertTriangle, Paperclip } from 'lucide-react'
import type { PendingAction } from '@/bindings/PendingAction'
import { getDraft, qk } from '@/lib/api'
import { cx, fmtAddress, fmtBytes, fmtRelative } from '@/lib/format'
import { realArgs } from '@/lib/pendingVerb'
import { keyHint } from '@/lib/shortcuts'
import { Button } from '@/components/ui/Button'
import { Chip } from '@/components/ui/Chip'
import { Tip } from '@/components/ui/Tooltip'
import { ErrorCard } from '@/components/ErrorCard'
import { MessageBody } from '@/components/MessageBody'
import { RevisionLine } from './RevisionLine'

/** The draft a send proposal names, from its real arguments. */
export function draftRef(p: Pick<PendingAction, 'realArguments'>): { digId: string; draftId: string } | null {
  const real = realArgs(p)
  return typeof real.digId === 'string' && typeof real.draftId === 'string' ? { digId: real.digId, draftId: real.draftId } : null
}

const addresses = (v: unknown): string => (Array.isArray(v) ? v.map((a) => (typeof a === 'string' ? a : a && typeof a === 'object' && 'email' in a ? fmtAddress(a as { email: string; name: string | null }) : '')).filter(Boolean).join(', ') : '')

export function SendCard({
  p,
  selected,
  onSelect,
  busy,
  error,
  directorAuthored,
  onSend,
  onEdit,
  onDecline,
  onOpenConversation,
}: {
  p: PendingAction
  selected: boolean
  onSelect: () => void
  busy: boolean
  error: unknown
  /** Null while the Activity that would say is still loading. */
  directorAuthored: boolean | null
  onSend: () => void
  onEdit: () => void
  onDecline: () => void
  onOpenConversation: (() => void) | null
}) {
  const real = realArgs(p)
  const ref = draftRef(p)
  const draft = useQuery({ queryKey: ref ? qk.draft(ref.digId, ref.draftId) : ['draft', 'none'], queryFn: () => getDraft(ref!.digId, ref!.draftId), enabled: !!ref, retry: false })
  const untrusted = (p.principal.kind === 'director' || p.principal.kind === 'expedition') && p.principal.read_untrusted
  const key = (id: string) => (selected ? ` (${keyHint(id)})` : '')
  const from = typeof real.from === 'string' ? real.from : (draft.data?.from?.email ?? null)
  const subject = typeof real.subject === 'string' ? real.subject : (draft.data?.subject ?? '')
  const to = addresses(real.to) || (draft.data ? draft.data.to.map(fmtAddress).join(', ') : '')
  const cc = addresses(real.cc) || (draft.data ? draft.data.cc.map(fmtAddress).join(', ') : '')
  const declineLine = directorAuthored === null ? 'Decline the proposal' : directorAuthored ? 'Decline: the Director wrote this draft, so declining deletes it' : 'Decline: you started this draft, so it stays in Drafts'

  return (
    <li
      tabIndex={0}
      aria-current={selected ? 'true' : undefined}
      aria-label={`Send "${subject || '(no subject)'}"`}
      onFocusCapture={onSelect}
      onClick={onSelect}
      className={cx('rounded-md border bg-paper p-3 text-xs focus:outline-none', selected ? 'border-ochre ring-1 ring-ochre/40' : 'border-line')}
    >
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium selectable">{p.summary}</div>
          <RevisionLine p={p} />
          <dl className="mt-1 grid grid-cols-[3.5rem_1fr] gap-x-2 gap-y-0.5">
            <dt className="text-clay">From</dt>
            <dd className="selectable">{from ?? 'the account’s address'}</dd>
            <dt className="text-clay">To</dt>
            <dd className="selectable">{to || <span className="text-rust">nobody</span>}</dd>
            {cc ? (
              <>
                <dt className="text-clay">Cc</dt>
                <dd className="selectable">{cc}</dd>
              </>
            ) : null}
            <dt className="text-clay">Subject</dt>
            <dd className="font-medium selectable">{subject || '(no subject)'}</dd>
            <dt className="text-clay">Reason</dt>
            <dd className="selectable">{p.reason}</dd>
          </dl>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-clay">
            <span>{fmtRelative(p.createdAt)}</span>
            {onOpenConversation ? (
              <button type="button" className="text-ochre hover:underline" onClick={onOpenConversation}>
                Open the conversation
              </button>
            ) : null}
          </div>
        </div>
        {untrusted ? (
          <Tip text="The Director read mail content in this task, so sending needs your approval: the dialog shows the real recipients.">
            <span>
              <Chip tone="warn">
                <AlertTriangle className="size-3" /> read untrusted content
              </Chip>
            </span>
          </Tip>
        ) : null}
      </div>
      <div className="mt-2" aria-label="The message as it will go">
        {draft.data ? (
          <MessageBody html={draft.data.bodyHtml} text={draft.data.bodyText} digId={draft.data.digId} messageId={draft.data.inReplyTo ?? draft.data.id} maxHeight={360} collapseQuotes />
        ) : draft.error ? (
          <ErrorCard error={draft.error} onRetry={() => draft.refetch()} compact />
        ) : (
          <div className="text-clay">Loading the draft…</div>
        )}
        {draft.data?.attachments.length ? (
          <ul className="mt-1 flex flex-wrap gap-1" aria-label="Attachments">
            {draft.data.attachments.map((a) => (
              <li key={a.id}>
                <Chip title={`${a.mimeType} · ${fmtBytes(a.sizeBytes)}`}>
                  <Paperclip className="size-3" /> {a.filename}
                </Chip>
              </li>
            ))}
          </ul>
        ) : null}
      </div>
      {error ? (
        <div className="mt-2">
          <ErrorCard error={error} compact />
        </div>
      ) : null}
      <div className="mt-2 flex flex-wrap items-center gap-1">
        <Button size="sm" variant="primary" busy={busy} disabledReason={draft.error ? 'The draft could not be loaded' : null} onClick={onSend} title={`Send it; the dialog shows the real recipients first${key('proposal_apply')}`}>
          Send
        </Button>
        <Button size="sm" disabledReason={ref ? null : 'The proposal names no draft'} onClick={onEdit} title={`Open the composer on this draft; the proposal stays here and the composer’s Send applies it${key('proposal_adjust')}`}>
          Edit
        </Button>
        <Button size="sm" variant="ghost" busy={busy} onClick={onDecline} title={`${declineLine}${key('proposal_decline')}`}>
          Decline
        </Button>
        <span className="ml-1 text-clay">{directorAuthored === null ? '' : directorAuthored ? 'Declining deletes the draft (the Director wrote it).' : 'Declining keeps your draft.'}</span>
      </div>
    </li>
  )
}
