/**
 * The composer (docs/DAILY_DRIVER_PLAN.md §5–§8): one draft, formatted,
 * as a slide-over or popped out into the content area (`/compose/…`).
 * Reply, reply all, forward, new message and a Director draft to edit all
 * share it.
 *
 * Rust assembles the draft on every save: the client sends the person's
 * own words (the editor's HTML, or the text in plain-text mode), the
 * recipients, the subject, the From, the signature choice and the reply
 * link; Rust sanitizes, inserts the signature once, quotes the original
 * once and derives the text part. The editor therefore never inserts the
 * signature or the quote, and only adopts the saved HTML when it brought
 * one of those blocks (`shouldAdoptReturnedHtml`), so an autosave does not
 * move the cursor. A new message is created on the first autosave; a reply
 * or forward is created on open so the quoted original shows at once.
 *
 * Files go through the attachment Actions, never the save: the paperclip,
 * a drop and Insert image each run `add_draft_attachment` and the chips
 * show what Rust stored. A forward carries the original's files as
 * `forwarded` references on create. Send goes through `send_message`:
 * with the undo-send delay on it is scheduled and the toast counts the
 * delay down with Undo (`sendFlow`); off, the dialog shows the real
 * recipients first; Send later gives a time. A draft that came from a
 * Director send card confirms that pending proposal instead.
 */
import { useCallback, useEffect, useRef, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import { ExternalLink, ImagePlus, PanelRightClose, Paperclip, Trash2, X } from 'lucide-react'
import type { Dig } from '@/bindings/Dig'
import type { Draft } from '@/bindings/Draft'
import type { DraftAttachment } from '@/bindings/DraftAttachment'
import type { DraftAttachmentSource } from '@/bindings/DraftAttachmentSource'
import type { Message } from '@/bindings/Message'
import type { PendingAction } from '@/bindings/PendingAction'
import type { SignatureChoice } from '@/bindings/SignatureChoice'
import { getDraft, qk } from '@/lib/api'
import { defaultFrom, htmlToText, isOwnFrom, ownAddresses, shouldAdoptReturnedHtml, stripSignature, textToHtml } from '@/lib/compose'
import { cx, fmtAddress, fmtDateTime } from '@/lib/format'
import { attachmentsTotal, chooseFiles, fileHints, fmtSendAt, isImageType, mockDropPath, overLimitReason } from '@/lib/outgoing'
import { realArgs } from '@/lib/pendingVerb'
import { useDigs, useSettings } from '@/lib/queries'
import { keyHint } from '@/lib/shortcuts'
import { useComposer, useUi, toast, type ComposerOpen } from '@/lib/stores'
import { useAction } from '@/lib/useAction'
import { useShortcuts } from '@/lib/useShortcuts'
import { Button } from '@/components/ui/Button'
import { Menu } from '@/components/ui/Menu'
import { Select } from '@/components/ui/Select'
import { Switch } from '@/components/ui/Switch'
import { inputClass } from '@/components/ui/Field'
import { Note } from '@/components/ui/Note'
import { ComposerAttachments, useFileDrop, type DroppedFiles } from './ComposerAttachments'
import { EMPTY_HTML, RichEditor, type RichEditorHandle } from './RichEditor'
import { RecipientField } from './RecipientField'
import { SendControls } from './SendControls'
import { announceSend } from './sendFlow'

const AUTOSAVE_MS = 1000

/** The empty draft a new message starts from; `id` is '' until the first save creates it. */
export function blankDraft(digId: string): Draft {
  return { id: '', digId, providerId: null, threadId: null, inReplyTo: null, to: [], cc: [], bcc: [], subject: '', bodyText: '', updatedAt: '', bodyHtml: null, plainText: false, from: null, signature: 'account', attachments: [], sendAt: null, sending: false }
}

const escapeHtml = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

/** The original's files as a forward carries them: references Rust fetches once at send time; the person can remove chips first. */
export function forwardedAttachments(m: Pick<Message, 'id' | 'attachments'>): DraftAttachment[] {
  return m.attachments
    .filter((a) => a.providerId)
    .map((a, i) => ({ id: `fwd_${m.id}_${i}`, filename: a.filename, mimeType: a.mimeType, sizeBytes: Number(a.sizeBytes), inlineCid: a.contentId, source: { kind: 'forwarded', messageId: m.id, attachmentId: a.providerId! } }))
}

export function useComposerActions() {
  const { run } = useAction()
  const show = useComposer((s) => s.show)
  const digs = useDigs()
  const uiDig = useUi((s) => s.digId)
  const digOf = useCallback((id: string): Dig | undefined => digs.data?.find((d) => d.id === id), [digs.data])
  const create = useCallback(
    async (digId: string, draft: Partial<Draft>, mode: ComposerOpen['mode']) => {
      const out = await run<Draft>('create_draft', { digId, draft }, { successToast: false })
      if (out) show({ digId, draft: out.result, mode })
    },
    [run, show],
  )
  return {
    compose: (digId?: string) => {
      const d = digId ?? uiDig ?? digs.data?.[0]?.id
      if (!d) {
        toast('Add a Dig before composing', { kind: 'warn' })
        return
      }
      show({ digId: d, draft: blankDraft(d), mode: 'new' })
    },
    reply: (m: Message, all = false) => {
      const dig = digOf(m.digId)
      const own = new Set(ownAddresses(dig ?? { email: '', name: '', aliases: [] }).map((a) => a.email.toLowerCase()))
      const to = m.isSent ? m.to : [m.headers.replyTo ?? m.from]
      const cc = all ? [...m.to, ...m.cc].filter((a) => a.email !== m.from.email && !own.has(a.email.toLowerCase())) : []
      void create(m.digId, { threadId: m.threadId, inReplyTo: m.id, to, cc, subject: m.subject.startsWith('Re:') ? m.subject : `Re: ${m.subject}`, bodyHtml: EMPTY_HTML, from: dig ? defaultFrom(dig, m) : null, signature: 'account', plainText: false }, 'reply')
    },
    forward: (m: Message) => {
      const header = `<p>---------- Forwarded message ----------<br>From: ${escapeHtml(fmtAddress(m.from))}<br>Date: ${escapeHtml(fmtDateTime(m.date))}<br>Subject: ${escapeHtml(m.subject)}<br>To: ${escapeHtml(m.to.map(fmtAddress).join(', '))}</p>`
      void create(m.digId, { threadId: null, inReplyTo: m.id, to: [], subject: m.subject.startsWith('Fwd:') ? m.subject : `Fwd: ${m.subject}`, bodyHtml: `${EMPTY_HTML}${header}`, signature: 'account', plainText: false, attachments: forwardedAttachments(m) }, 'forward')
    },
    /** Edit the draft behind a Director send card; the proposal stays pending and the composer's Send confirms it. */
    edit: async (pending: PendingAction) => {
      const real = realArgs(pending)
      const digId = typeof real.digId === 'string' ? real.digId : null
      const draftId = typeof real.draftId === 'string' ? real.draftId : null
      if (!digId || !draftId) {
        toast('This proposal names no draft to edit', { kind: 'warn' })
        return
      }
      try {
        const draft = await getDraft(digId, draftId)
        show({ digId, draft, mode: 'edit', pending })
      } catch {
        toast('The draft could not be loaded', { body: 'It may have been sent or deleted since the Director proposed it.', kind: 'error' })
      }
    },
  }
}

/** The slide-over: hidden while the draft is popped out into the content area. */
export function ComposerPanel() {
  const open = useComposer((s) => s.open)
  if (!open || open.popped) return null
  return (
    <aside className="fixed bottom-0 right-4 z-30 flex max-h-[85vh] w-[680px] max-w-[92vw] flex-col rounded-t-lg border border-b-0 border-line bg-paper shadow-2xl fade-in" aria-label="Composer" role="dialog">
      <ComposerBody key={`${open.digId}:${open.draft.id || 'new'}:${open.mode}`} open={open} />
    </aside>
  )
}

/**
 * The popped-out composer (`⌘⇧O`): the same draft filling the content
 * area so a long reply can sit beside the inbox. A route rather than a
 * second Tauri window: the draft, the confirm queue and the shortcuts
 * stay in the one webview.
 */
export default function ComposePage() {
  const { digId, draftId } = useParams()
  const open = useComposer((s) => s.open)
  const show = useComposer((s) => s.show)
  const [error, setError] = useState<string | null>(null)
  const matches = !!open && open.digId === digId && open.draft.id === draftId
  useEffect(() => {
    if (matches || !digId || !draftId) return
    let cancelled = false
    getDraft(digId, draftId)
      .then((draft) => {
        if (!cancelled) show({ digId, draft, mode: 'edit', popped: true })
      })
      .catch(() => {
        if (!cancelled) setError('This draft no longer exists.')
      })
    return () => {
      cancelled = true
    }
  }, [matches, digId, draftId, show])
  if (!matches) return <div className="p-6 text-sm text-clay">{error ?? 'Loading the draft…'}</div>
  return (
    <section className="flex min-h-0 flex-1 flex-col" aria-label="Composer" role="dialog">
      <ComposerBody key={`${open.digId}:${open.draft.id}`} open={open} />
    </section>
  )
}

type Patch = Partial<Pick<Draft, 'to' | 'cc' | 'bcc' | 'subject' | 'from' | 'signature' | 'plainText' | 'bodyText'>>

/** One file to attach, as `add_draft_attachment` takes it. */
interface Attach {
  source: DraftAttachmentSource
  inline?: boolean
  filename?: string
  mimeType?: string
}

function ComposerBody({ open }: { open: ComposerOpen }) {
  const close = useComposer((s) => s.close)
  const setPopped = useComposer((s) => s.setPopped)
  const nav = useNavigate()
  const { run, apply } = useAction()
  const qc = useQueryClient()
  const digs = useDigs()
  const settings = useSettings()
  const [draft, setDraft] = useState<Draft>(open.draft)
  const [showCcBcc, setShowCcBcc] = useState(open.draft.cc.length > 0 || open.draft.bcc.length > 0)
  const [saved, setSaved] = useState<string | null>(open.draft.id ? open.draft.updatedAt : null)
  const [saving, setSaving] = useState(false)
  const [sending, setSending] = useState(false)
  const [attaching, setAttaching] = useState(0)
  const [pickerOpen, setPickerOpen] = useState(false)
  const editor = useRef<RichEditorHandle>(null)
  const panel = useRef<HTMLDivElement>(null)
  const html = useRef(open.draft.bodyHtml ?? EMPTY_HTML)
  const dirty = useRef(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const chain = useRef<Promise<Draft>>(Promise.resolve(open.draft))
  const latest = useRef(draft)
  latest.current = draft
  const popped = !!open.popped
  const dig = (digs.data ?? []).find((d) => d.id === draft.digId) ?? null
  const delaySeconds = settings.data?.compose.undoSendSeconds ?? 10
  /** A scheduled draft is frozen until the send is cancelled; Rust refuses every change. */
  const scheduled = !!draft.sendAt
  const frozen = scheduled ? 'Scheduled; cancel the send to change it' : null

  /** The draft as the Action receives it: the person's words and choices, nothing Rust assembles. */
  const payload = useCallback((d: Draft): Partial<Draft> => {
    const text = d.plainText ? d.bodyText : htmlToText(html.current)
    return { threadId: d.threadId, inReplyTo: d.inReplyTo, to: d.to, cc: d.cc, bcc: d.bcc, subject: d.subject, from: d.from, signature: d.signature, plainText: d.plainText, bodyHtml: d.plainText ? null : html.current, bodyText: text }
  }, [])

  /** What a returned draft settles: the id and what Rust assembled, over what the person has typed since. */
  const adopt = useCallback(
    (returned: Draft, sentHtml: string | null): Draft => {
      const merged: Draft = { ...latest.current, id: returned.id, providerId: returned.providerId, updatedAt: returned.updatedAt, bodyHtml: returned.bodyHtml, bodyText: returned.bodyText, attachments: returned.attachments, sendAt: returned.sendAt, sending: returned.sending }
      latest.current = merged
      setDraft(merged)
      setSaved(returned.updatedAt)
      if (sentHtml !== null && !merged.plainText && editor.current && html.current === sentHtml && shouldAdoptReturnedHtml(sentHtml, returned.bodyHtml)) {
        html.current = returned.bodyHtml ?? sentHtml
        editor.current.setHTML(html.current)
      }
      void qc.invalidateQueries({ queryKey: qk.drafts(merged.digId) })
      if (returned.id) void qc.invalidateQueries({ queryKey: qk.draft(merged.digId, returned.id) })
      return merged
    },
    [qc],
  )

  /** One save at a time: the first creates the draft, so a second typing burst must wait for the id. */
  const save = useCallback((): Promise<Draft> => {
    chain.current = chain.current.then(async (prev) => {
      if (!dirty.current || latest.current.sendAt) return prev
      dirty.current = false
      const d = latest.current
      const sentHtml = html.current
      setSaving(true)
      try {
        const out = d.id ? await run<Draft>('update_draft', { digId: d.digId, draft: { id: d.id, ...payload(d) } }, { successToast: false, toastErrors: true }) : await run<Draft>('create_draft', { digId: d.digId, draft: payload(d) }, { successToast: false, toastErrors: true })
        if (!out) return prev
        return adopt(out.result, sentHtml)
      } catch {
        dirty.current = true
        return prev
      } finally {
        setSaving(false)
      }
    })
    return chain.current
  }, [run, payload, adopt])

  const touch = useCallback(() => {
    dirty.current = true
    if (timer.current) clearTimeout(timer.current)
    timer.current = setTimeout(() => void save(), AUTOSAVE_MS)
  }, [save])
  const patch = (p: Patch) => {
    if (frozen) return
    setDraft((d) => {
      const next = { ...d, ...p }
      latest.current = next
      return next
    })
    touch()
  }
  useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current)
  }, [])

  const finish = useCallback(() => {
    close()
    if (popped) nav(-1)
  }, [close, popped, nav])
  const closeAndSave = useCallback(() => {
    if (timer.current) clearTimeout(timer.current)
    void save().finally(finish)
  }, [save, finish])

  // ---- Attachments: each file is one Action; the chips show what Rust stored.

  /** The draft must exist before a file can be attached to it. */
  const ensureDraft = useCallback(async (): Promise<Draft | null> => {
    if (timer.current) clearTimeout(timer.current)
    if (!latest.current.id) dirty.current = true
    const d = await save()
    return d.id ? d : null
  }, [save])

  const addAttachments = useCallback(
    async (items: Attach[]): Promise<DraftAttachment[]> => {
      if (!items.length) return []
      const d = await ensureDraft()
      if (!d) return []
      setAttaching((n) => n + items.length)
      const added: DraftAttachment[] = []
      try {
        for (const it of items) {
          const out = await run<{ draft: Draft; attachment: DraftAttachment }>('add_draft_attachment', { digId: d.digId, draftId: d.id, source: it.source, ...(it.inline ? { inline: true } : {}), ...(it.filename ? { filename: it.filename } : {}), ...(it.mimeType ? { mimeType: it.mimeType } : {}) }, { successToast: false, digId: d.digId }).catch(() => null)
          if (!out) continue
          adopt(out.result.draft, null)
          added.push(out.result.attachment)
        }
      } finally {
        setAttaching((n) => n - items.length)
      }
      return added
    },
    [ensureDraft, run, adopt],
  )

  const removeAttachment = useCallback(
    async (a: DraftAttachment) => {
      const d = latest.current
      if (!d.id) return
      const out = await run<{ draft: Draft }>('remove_draft_attachment', { digId: d.digId, draftId: d.id, attachmentId: a.id }, { digId: d.digId }).catch(() => null)
      if (!out) return
      adopt(out.result.draft, null)
      // An inline image leaves the body with its chip.
      if (a.inlineCid && editor.current && !d.plainText) {
        const doc = new DOMParser().parseFromString(`<body>${html.current}</body>`, 'text/html')
        doc.querySelectorAll(`img[src="cid:${a.inlineCid}"]`).forEach((el) => el.remove())
        html.current = doc.body.innerHTML || EMPTY_HTML
        editor.current.setHTML(html.current)
        touch()
      }
    },
    [run, adopt, touch],
  )

  const local = (path: string, inline = false): Attach => ({ source: { kind: 'local', path }, ...fileHints(path), inline })

  const attachFiles = async () => {
    const paths = await chooseFiles()
    await addAttachments(paths.map((p) => local(p)))
  }
  /** An image placed in the body: attached inline and referenced by `cid:`; the editor shows a labelled box where it will be. */
  const insertImage = async () => {
    const paths = (await chooseFiles()).filter((p) => isImageType(fileHints(p).mimeType))
    if (!paths.length) {
      toast('Choose an image file to place inline', { kind: 'warn' })
      return
    }
    const added = await addAttachments(paths.map((p) => local(p, true)))
    for (const a of added) if (a.inlineCid) editor.current?.insertImage(`cid:${a.inlineCid}`, a.filename)
  }
  const onDrop = useCallback(
    (d: DroppedFiles) => {
      const items: Attach[] = [...(d.paths ?? []).map((p) => local(p)), ...(d.files ?? []).map((f) => ({ source: { kind: 'local' as const, path: mockDropPath(f.name) }, filename: f.name, mimeType: f.type || fileHints(f.name).mimeType }))]
      void addAttachments(items)
    },
    [addAttachments],
  )
  const dropping = useFileDrop(panel, onDrop, !frozen)

  // ---- Send

  const recipients = draft.to.length + draft.cc.length + draft.bcc.length
  const fromOk = !dig || isOwnFrom(dig, draft.from)
  const limit = overLimitReason(draft.attachments)
  const sendDisabled = frozen ? frozen : sending ? 'Sending…' : attaching ? 'Attaching…' : recipients === 0 ? 'Add at least one recipient' : !fromOk ? 'From must be this account or one of its aliases' : limit

  const send = useCallback(
    async (sendAt?: string) => {
      if (sendDisabled) return
      if (timer.current) clearTimeout(timer.current)
      setSending(true)
      try {
        const d = await save()
        if (!d.id) return
        if (open.pending) {
          const out = await apply(open.pending, { successToast: 'Sent', offerUndo: false, digId: d.digId })
          if (out) finish()
          return
        }
        const out = await run('send_message', { digId: d.digId, draftId: d.id, ...(sendAt ? { sendAt } : {}) }, { successToast: false, digId: d.digId })
        if (!out) return
        finish()
        announceSend({ outcome: out, digId: d.digId, draftId: d.id, totalBytes: attachmentsTotal(d.attachments), run, qc })
      } catch {
        /* the Action layer's error toast said why */
      } finally {
        setSending(false)
      }
    },
    [sendDisabled, save, open.pending, apply, run, finish, qc],
  )

  const cancelSend = async () => {
    const d = latest.current
    const out = await run('cancel_send', { digId: d.digId, draftId: d.id }, { digId: d.digId }).catch(() => null)
    if (!out) return
    const next = { ...latest.current, sendAt: null, sending: false }
    latest.current = next
    setDraft(next)
  }

  const popOut = useCallback(async () => {
    if (popped) {
      setPopped(false)
      nav(-1)
      return
    }
    dirty.current = dirty.current || !draft.id
    const d = await save()
    if (!d.id) return
    setPopped(true)
    nav(`/compose/${d.digId}/${d.id}`)
  }, [popped, setPopped, nav, save, draft.id])

  const openPicker = useCallback(() => {
    if (!sendDisabled && !open.pending) setPickerOpen(true)
  }, [sendDisabled, open.pending])
  useShortcuts('composer', { send: () => void send(), send_later: openPicker, pop_out: () => void popOut() })
  // Escape closes and saves, ⌘↵ sends, ⌘⇧↵ opens Send later, ⌘⇧O pops out:
  // taken on the way down so neither the page under the composer nor the
  // editor's own keymap (Mod-Enter is a hard break in ProseMirror) sees them.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey
      if (e.key === 'Escape') {
        const t = e.target instanceof HTMLElement ? e.target : null
        // An open picker, suggestion list, link box or dialog above the composer takes Escape first.
        if (t?.closest('[role="listbox"], [role="group"][aria-label="Link address"], [role="dialog"]:not([aria-label="Composer"])') || t?.matches('[role="combobox"][aria-expanded="true"]')) return
        e.stopPropagation()
        closeAndSave()
      } else if (mod && e.key === 'Enter') {
        e.preventDefault()
        e.stopPropagation()
        if (e.shiftKey) openPicker()
        else void send()
      } else if (mod && e.shiftKey && e.key.toLowerCase() === 'o') {
        e.preventDefault()
        e.stopPropagation()
        void popOut()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [closeAndSave, send, popOut, openPicker])

  const discard = async () => {
    if (timer.current) clearTimeout(timer.current)
    dirty.current = false
    const d = await chain.current
    if (d.id) {
      const out = await run('delete_draft', { digId: d.digId, draftId: d.id }, { successToast: 'Draft discarded' })
      if (!out) return
    }
    finish()
  }

  const setSignature = (choice: SignatureChoice) => {
    if (choice === 'none' && editor.current) {
      html.current = stripSignature(html.current)
      editor.current.setHTML(html.current)
    }
    patch({ signature: choice })
  }
  /** Before the first save only: the draft belongs to no account yet, and an alias belongs to the old one. */
  const setAccount = (digId: string) =>
    setDraft((d) => {
      const next = { ...d, digId, from: null }
      latest.current = next
      return next
    })
  const setPlainText = (plain: boolean) => {
    if (plain) {
      patch({ plainText: true, bodyText: htmlToText(html.current) })
    } else {
      html.current = textToHtml(draft.bodyText) || EMPTY_HTML
      patch({ plainText: false })
    }
  }

  const title = open.pending ? 'Edit the Director’s draft' : open.mode === 'reply' ? 'Reply' : open.mode === 'forward' ? 'Forward' : open.mode === 'edit' ? 'Draft' : 'New message'
  const fromOptions = dig ? ownAddresses(dig).map((a) => ({ value: a.email, label: fmtAddress(a) })) : []
  const accountOptions = (digs.data ?? []).map((d) => ({ value: d.id, label: `${d.name} <${d.email}>` }))
  const ccBcc = (
    <button type="button" className="text-xs text-clay hover:text-ink" onClick={() => setShowCcBcc(true)} title="Add Cc and Bcc fields">
      Cc Bcc
    </button>
  )
  const hint = open.pending ? 'Sending applies the Director’s proposal.' : delaySeconds > 0 ? `${delaySeconds} s to undo after Send.` : 'Sent mail cannot be unsent.'

  return (
    <div ref={panel} className={cx('relative flex min-h-0 flex-1 flex-col', popped && 'mx-auto w-full max-w-4xl', dropping && 'ring-2 ring-inset ring-ochre')} data-dropping={dropping || undefined}>
      {dropping ? (
        <div className="pointer-events-none absolute inset-0 z-10 grid place-items-center bg-paper/70 text-sm font-medium text-ochre" aria-live="polite">
          Drop to attach
        </div>
      ) : null}
      <div className="flex items-center justify-between border-b border-line px-3 py-2">
        <div className="text-sm font-semibold">{title}</div>
        <div className="flex items-center gap-2 text-xs text-clay">
          {saving ? <span role="status">Saving…</span> : attaching ? <span role="status">Attaching…</span> : saved ? <span>Saved {fmtDateTime(saved)}</span> : <span>Not saved yet</span>}
          <Button size="sm" variant="ghost" icon={popped ? <PanelRightClose /> : <ExternalLink />} onClick={() => void popOut()} title={popped ? `Back to the slide-over (${keyHint('pop_out')})` : `Pop the composer out into its own window (${keyHint('pop_out')})`} aria-label={popped ? 'Dock the composer' : 'Pop the composer out'} />
          <button type="button" aria-label="Close composer" title="Close and keep the draft (Esc)" className="rounded p-0.5 hover:bg-sand" onClick={closeAndSave}>
            <X className="size-4" />
          </button>
        </div>
      </div>
      {scheduled && draft.sendAt ? (
        <Note tone="neutral" className="mx-3 mt-2">
          <span className="flex flex-wrap items-center gap-2">
            Scheduled: sends {fmtSendAt(draft.sendAt)}. Cancel the send to change it.
            <Button size="sm" onClick={() => void cancelSend()} title="Cancel the send; the draft reopens for editing (Undo in the toast schedules it again)">
              Cancel send
            </Button>
          </span>
        </Note>
      ) : null}
      <div className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-auto px-3 py-2 text-sm">
        {open.mode === 'new' && !draft.id && accountOptions.length > 1 ? (
          <div className="flex items-center gap-2">
            <span className="w-12 shrink-0 text-xs text-clay">Account</span>
            <Select label="Send from account" size="sm" value={draft.digId} onChange={setAccount} options={accountOptions} className="flex-1" />
          </div>
        ) : null}
        {fromOptions.length > 1 ? (
          <div className="flex items-center gap-2">
            <span className="w-12 shrink-0 text-xs text-clay">From</span>
            <Select label="From" size="sm" value={draft.from?.email ?? dig!.email} onChange={(v) => patch({ from: v.toLowerCase() === dig!.email.toLowerCase() ? null : (ownAddresses(dig!).find((a) => a.email === v) ?? null) })} options={fromOptions} className="flex-1" />
          </div>
        ) : null}
        <RecipientField label="To" value={draft.to} onChange={(to) => patch({ to })} digId={draft.digId} autoFocus={open.mode === 'new' || open.mode === 'forward'} trailing={showCcBcc ? null : ccBcc} />
        {showCcBcc ? <RecipientField label="Cc" value={draft.cc} onChange={(cc) => patch({ cc })} digId={draft.digId} /> : null}
        {showCcBcc ? <RecipientField label="Bcc" value={draft.bcc} onChange={(bcc) => patch({ bcc })} digId={draft.digId} /> : null}
        <label className="flex items-center gap-2">
          <span className="w-12 shrink-0 text-xs text-clay">Subject</span>
          <input className={inputClass} value={draft.subject} onChange={(e) => patch({ subject: e.target.value })} aria-label="Subject" readOnly={scheduled} />
        </label>
        {draft.plainText ? (
          <textarea className={cx(inputClass, 'mono min-h-48 flex-1 resize-y text-[13px]')} value={draft.bodyText} onChange={(e) => patch({ bodyText: e.target.value })} aria-label="Message body" placeholder="Write your message" spellCheck readOnly={scheduled} />
        ) : (
          <RichEditor
            ref={editor}
            initialHtml={html.current}
            onChange={(h) => {
              html.current = h
              touch()
            }}
            placeholder="Write your message"
            ariaLabel="Message body"
            autoFocus={open.mode === 'reply'}
            images="note"
            className="min-h-0 flex-1"
            minHeightClass={popped ? 'min-h-[40vh]' : 'min-h-56'}
          />
        )}
        <ComposerAttachments attachments={draft.attachments} onRemove={(a) => void removeAttachment(a)} disabledReason={frozen} />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line px-3 py-2">
        <div className="flex items-center gap-3">
          <Button size="sm" variant="ghost" icon={<Trash2 />} onClick={() => void discard()} title={draft.id ? 'Delete the draft (Undo in the toast)' : 'Close without keeping anything'}>
            Discard
          </Button>
          <Menu
            label="Attach"
            align="start"
            items={[
              { label: 'Attach files…', onSelect: () => void attachFiles() },
              { label: 'Insert image inline…', onSelect: () => void insertImage(), disabledReason: draft.plainText ? 'Plain text carries no inline images' : null },
            ]}
            trigger={<Button size="sm" variant="ghost" icon={<Paperclip />} disabledReason={frozen} title="Attach files, or place an image in the body; you can also drop files on the composer" aria-label="Attach" />}
          />
          {draft.plainText ? null : (
            <Button size="sm" variant="ghost" icon={<ImagePlus />} onClick={() => void insertImage()} disabledReason={frozen} title="Place an image file in the body; it is sent inline" aria-label="Insert image inline" className="px-1.5" />
          )}
          <label className="flex items-center gap-1.5 text-xs text-ink-2">
            <Switch checked={draft.plainText} onChange={setPlainText} label="Plain text" />
            Plain text
          </label>
          <label className="flex items-center gap-1.5 text-xs text-ink-2">
            Signature
            <Select label="Signature" size="sm" value={draft.signature} onChange={(v) => setSignature(v as SignatureChoice)} options={[{ value: 'account', label: dig?.signature ? 'Account' : 'Account (none set)' }, { value: 'none', label: 'None' }]} />
          </label>
        </div>
        <div className="flex items-center gap-2">
          <span className="text-xs text-clay">{limit ?? hint}</span>
          <SendControls disabledReason={sendDisabled} sending={sending} delaySeconds={delaySeconds} pending={!!open.pending} onSend={() => void send()} onSendLater={(at) => void send(at)} pickerOpen={pickerOpen} onPickerOpen={setPickerOpen} />
        </div>
      </div>
    </div>
  )
}
