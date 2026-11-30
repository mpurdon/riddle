/**
 * A message's attachments as chips that do things (docs/DAILY_DRIVER_PLAN.md
 * §4). The chip is a button: click opens with the default app; hovering or
 * focusing it reveals Quick Look (space while the chip is focused; macOS
 * only) and Save…, and a list of two or more offers Save all….
 *
 * The first open fetches the bytes from Gmail (the chip shows a ring until
 * they land); after that the shell opens the cached file at once. Where the
 * bytes are is a query keyed on the attachment, so the chips and Save all
 * share one fetch. Open from Spoil or Contamination asks first, naming the
 * disposition and the reason; Quick Look and Save do not (neither runs the
 * file). An attachment Gmail gave no id, or whose message is gone at Gmail,
 * says so on the chip instead of failing on click.
 */
import { useState, type KeyboardEvent } from 'react'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { Download, Eye, FileText, Image as ImageIcon, LoaderCircle, Paperclip } from 'lucide-react'
import type { AttachmentMeta } from '@/bindings/AttachmentMeta'
import type { Disposition } from '@/bindings/Disposition'
import type { FetchedAttachment } from '@/bindings/FetchedAttachment'
import { attachmentPreview, fetchAttachment, openAttachment, qk, quickLook, saveAttachment, saveAttachments } from '@/lib/api'
import { canThumbnail, chooseDirectory, chooseSavePath, isImage, isMac, isPdf, needsOpenConfirmation, openAnywayText } from '@/lib/attachments'
import { cx, fmtBytes } from '@/lib/format'
import { toRiddleError } from '@/lib/ipc'
import { toast } from '@/lib/stores'
import { Button } from './ui/Button'
import { Dialog } from './ui/Dialog'

export interface AttachmentChipsProps {
  attachments: AttachmentMeta[]
  digId: string
  messageId: string
  /** The message page: the type beside the size, and a thumbnail for an image once it is fetched. */
  showType?: boolean
  className?: string
  /** The message's disposition and the explanation's reason, for the Open confirmation from Spoil or Contamination. */
  disposition?: Disposition | null
  reason?: string | null
}

const NO_ID = 'Gmail gave this attachment no id, so it cannot be fetched'
const GONE = 'No longer in Gmail'

/** The bytes of one attachment, fetched once and remembered for the session. */
function fetched(qc: QueryClient, digId: string, messageId: string, attachmentId: string): Promise<FetchedAttachment> {
  const queryKey = qk.attachment(digId, messageId, attachmentId)
  const have = qc.getQueryData<FetchedAttachment>(queryKey)
  if (have) return Promise.resolve(have)
  return qc.fetchQuery({ queryKey, queryFn: () => fetchAttachment(digId, messageId, attachmentId), staleTime: Infinity, retry: false })
}

export function AttachmentChips({ attachments, digId, messageId, showType, className, disposition, reason }: AttachmentChipsProps) {
  const qc = useQueryClient()
  const [pendingOpen, setPendingOpen] = useState<{ a: AttachmentMeta; go: () => void } | null>(null)
  const [savingAll, setSavingAll] = useState(false)
  if (!attachments.length) return null
  const fetchable = attachments.filter((a) => a.providerId)

  const confirmOpen = (a: AttachmentMeta, go: () => void) => {
    if (needsOpenConfirmation(disposition)) setPendingOpen({ a, go })
    else go()
  }

  const saveAll = async () => {
    const dir = await chooseDirectory()
    if (!dir) return
    setSavingAll(true)
    try {
      const items: { path: string; filename: string }[] = []
      for (const a of fetchable) {
        const f = await fetched(qc, digId, messageId, a.providerId!)
        items.push({ path: f.path, filename: f.filename })
      }
      const written = await saveAttachments(items, dir)
      toast(`Saved ${written.length} attachment${written.length === 1 ? '' : 's'}`, { kind: 'success', body: dir })
    } catch (e) {
      const err = toRiddleError(e)
      toast('Could not save the attachments', { kind: 'error', body: err.kind === 'not_found' ? GONE : err.message })
    } finally {
      setSavingAll(false)
    }
  }

  return (
    <div className={cx('flex flex-wrap items-center gap-2', className)}>
      <ul className="flex flex-wrap gap-2" aria-label="Attachments">
        {attachments.map((a, i) => (
          <AttachmentChip key={`${a.filename}-${i}`} a={a} digId={digId} messageId={messageId} showType={showType} confirmOpen={confirmOpen} />
        ))}
      </ul>
      {fetchable.length > 1 ? (
        <Button size="sm" variant="ghost" icon={<Download />} onClick={() => void saveAll()} busy={savingAll} busyLabel="Saving…" title="Save every attachment into a folder you choose">
          Save all…
        </Button>
      ) : null}
      {pendingOpen && disposition ? (
        <Dialog
          open
          onOpenChange={(o) => !o && setPendingOpen(null)}
          title="Open this attachment?"
          description={openAnywayText(disposition, reason, pendingOpen.a.filename)}
          footer={
            <>
              <Button variant="ghost" autoFocus onClick={() => setPendingOpen(null)}>
                Cancel
              </Button>
              <Button
                variant="danger"
                onClick={() => {
                  const go = pendingOpen.go
                  setPendingOpen(null)
                  go()
                }}
              >
                Open anyway
              </Button>
            </>
          }
        />
      ) : null}
    </div>
  )
}

type Busy = 'open' | 'quick_look' | 'save' | null

function AttachmentChip({ a, digId, messageId, showType, confirmOpen }: { a: AttachmentMeta; digId: string; messageId: string; showType?: boolean; confirmOpen: (a: AttachmentMeta, go: () => void) => void }) {
  const qc = useQueryClient()
  const [busy, setBusy] = useState<Busy>(null)
  const [dead, setDead] = useState<string | null>(a.providerId ? null : NO_ID)
  const attachmentId = a.providerId ?? ''
  // An observer only: `fetched` fills the cache, this reports the ring and the path.
  const file = useQuery({ queryKey: qk.attachment(digId, messageId, attachmentId), queryFn: () => fetchAttachment(digId, messageId, attachmentId), enabled: false, staleTime: Infinity, retry: false })
  const path = file.data?.path ?? null
  const thumb = useQuery({ queryKey: ['attachment_preview', path], queryFn: () => attachmentPreview(path!, a.mimeType), enabled: !!showType && !!path && canThumbnail(a), staleTime: Infinity, retry: false })

  /** Fetch (once), then use the file; a cached path the maintenance job has since evicted is fetched again. */
  const withFile = async (use: (f: FetchedAttachment) => Promise<unknown>) => {
    const f = await fetched(qc, digId, messageId, attachmentId)
    try {
      await use(f)
    } catch (e) {
      if (toRiddleError(e).kind !== 'not_found') throw e
      qc.removeQueries({ queryKey: qk.attachment(digId, messageId, attachmentId) })
      await use(await fetched(qc, digId, messageId, attachmentId))
    }
  }

  const run = async (what: Exclude<Busy, null>, verb: string, go: () => Promise<void>) => {
    if (dead || busy) return
    setBusy(what)
    try {
      await go()
    } catch (e) {
      const err = toRiddleError(e)
      if (err.kind === 'not_found') setDead(GONE)
      else toast(`Could not ${verb} ${a.filename}`, { kind: 'error', body: err.message })
    } finally {
      setBusy(null)
    }
  }

  const open = () => confirmOpen(a, () => void run('open', 'open', () => withFile((f) => openAttachment(f.path))))
  const look = () => void run('quick_look', 'Quick Look', () => withFile((f) => quickLook(f.path)))
  const save = () =>
    void run('save', 'save', async () => {
      const to = await chooseSavePath(a.filename)
      if (!to) return
      await withFile((f) => saveAttachment(f.path, to))
      toast(`Saved ${a.filename}`, { kind: 'success', body: to })
    })

  // Space on the focused chip is Quick Look (shortcut `quick_look`); Enter stays Open.
  const onKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== ' ' || !isMac || dead) return
    e.preventDefault()
    if (e.type === 'keydown') look()
  }

  const fetching = file.isFetching
  const detail = showType ? `${a.mimeType} · ${fmtBytes(a.sizeBytes)}` : fmtBytes(a.sizeBytes)
  const title = dead ? dead : fetching ? `Fetching ${a.filename} from Gmail…` : file.data ? 'Open with the default app' : 'Open with the default app (the first open fetches it from Gmail)'
  const Icon = isImage(a) ? ImageIcon : isPdf(a) ? FileText : Paperclip
  return (
    <li className={cx('group flex items-stretch rounded border border-line bg-sand text-xs selectable', dead && 'opacity-60')}>
      <button
        type="button"
        onClick={open}
        onKeyDown={onKey}
        onKeyUp={onKey}
        aria-disabled={dead ? true : undefined}
        aria-busy={busy ? true : undefined}
        aria-label={`Open ${a.filename}`}
        title={title}
        className={cx('flex items-center gap-1.5 rounded-l px-2 py-1 text-left', dead ? 'cursor-not-allowed' : 'hover:bg-sand-2 active:bg-line')}
      >
        {fetching ? (
          <LoaderCircle className="size-3 shrink-0 animate-spin text-ochre" role="progressbar" aria-label={`Fetching ${a.filename} from Gmail`} />
        ) : thumb.data ? (
          <img src={thumb.data} alt="" className="size-8 shrink-0 rounded object-cover" />
        ) : (
          <Icon className="size-3 shrink-0 text-clay" aria-hidden />
        )}
        <span className="font-medium">{a.filename}</span>
        <span className="text-clay">{dead ? `· ${dead}` : detail}</span>
      </button>
      {!dead ? (
        <span className="flex items-center gap-0.5 pr-1 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100">
          {isMac ? (
            <button type="button" onClick={look} aria-label={`Quick Look ${a.filename}`} title="Quick Look (space while the chip is focused)" className="rounded p-1 text-clay hover:bg-sand-2 hover:text-ink">
              <Eye className="size-3.5" aria-hidden />
            </button>
          ) : null}
          <button type="button" onClick={save} aria-label={`Save ${a.filename}…`} title="Save… (choose where)" className="rounded p-1 text-clay hover:bg-sand-2 hover:text-ink">
            <Download className="size-3.5" aria-hidden />
          </button>
        </span>
      ) : null}
    </li>
  )
}
