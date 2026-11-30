/**
 * The account's signature (docs/DAILY_DRIVER_PLAN.md §5): formatted, an
 * image allowed as a data: URL (the sanitizer keeps those), saved as
 * `dig.signature = { html, text }` through `update_dig`. The text part is
 * a client approximation of the HTML; for a draft the authority is Rust's
 * `text_of_html`, so the plain part of a sent message is derived from the
 * HTML Rust assembled, not from this field.
 */
import { useRef, useState } from 'react'
import { ImagePlus, Save, Trash2 } from 'lucide-react'
import type { Dig } from '@/bindings/Dig'
import { htmlToText, sameHtml } from '@/lib/compose'
import { useAction } from '@/lib/useAction'
import { Button } from '@/components/ui/Button'
import { EMPTY_HTML, RichEditor, type RichEditorHandle } from '@/features/messages/RichEditor'

const MAX_IMAGE_BYTES = 512 * 1024

export function SignatureEditor({ dig }: { dig: Dig }) {
  const { run } = useAction()
  const editor = useRef<RichEditorHandle>(null)
  const file = useRef<HTMLInputElement>(null)
  const stored = dig.signature?.html ?? ''
  const [html, setHtml] = useState(stored)
  const [busy, setBusy] = useState(false)
  const [imageNote, setImageNote] = useState<string | null>(null)
  const empty = !html || sameHtml(html, EMPTY_HTML)
  const changed = !sameHtml(html || EMPTY_HTML, stored || EMPTY_HTML)

  const save = async () => {
    setBusy(true)
    try {
      const signature = empty ? undefined : { html, text: htmlToText(html) }
      const next: Dig = { ...dig }
      if (signature) next.signature = signature
      else delete next.signature
      await run('update_dig', { dig: next }, { successToast: signature ? `${dig.name}: signature saved` : `${dig.name}: signature removed` })
    } finally {
      setBusy(false)
    }
  }
  const remove = async () => {
    editor.current?.setHTML(EMPTY_HTML)
    setHtml('')
    const next: Dig = { ...dig }
    delete next.signature
    setBusy(true)
    try {
      await run('update_dig', { dig: next }, { successToast: `${dig.name}: signature removed` })
    } finally {
      setBusy(false)
    }
  }
  const addImage = (f: File | undefined) => {
    if (!f) return
    if (!f.type.startsWith('image/')) {
      setImageNote('Only an image can go in a signature')
      return
    }
    if (f.size > MAX_IMAGE_BYTES) {
      setImageNote('Keep a signature image under 512 KB; it travels with every message')
      return
    }
    const reader = new FileReader()
    reader.onload = () => {
      if (typeof reader.result === 'string') editor.current?.insertImage(reader.result, f.name)
      setImageNote(null)
    }
    reader.readAsDataURL(f)
  }

  return (
    <div className="flex flex-col gap-2">
      <RichEditor
        key={dig.id}
        ref={editor}
        initialHtml={stored}
        onChange={setHtml}
        placeholder="Your name, your title, a link"
        ariaLabel={`Signature for ${dig.name}`}
        images="inline"
        minHeightClass="min-h-24"
        toolbarEnd={
          <Button size="sm" variant="ghost" icon={<ImagePlus />} onClick={() => file.current?.click()} title="Add an image (kept inside the signature, under 512 KB)">
            Image
          </Button>
        }
      />
      <input ref={file} type="file" accept="image/*" className="hidden" aria-label="Signature image" onChange={(e) => addImage(e.target.files?.[0])} />
      {imageNote ? (
        <p role="status" className="text-xs text-rust">
          {imageNote}
        </p>
      ) : null}
      <div className="flex items-center gap-2">
        <p className="flex-1 text-xs text-ink-2">Inserted above the quote on a reply, at the end on new mail; each message can choose “None”. Formatting is kept; fonts and colours are not.</p>
        {dig.signature ? (
          <Button size="sm" variant="ghost" icon={<Trash2 />} busy={busy} onClick={() => void remove()} title="Remove the signature from this account">
            Remove
          </Button>
        ) : null}
        <Button size="sm" variant="primary" icon={<Save />} busy={busy} disabledReason={changed ? null : 'No changes to save'} onClick={() => void save()}>
          Save signature
        </Button>
      </div>
    </div>
  )
}
