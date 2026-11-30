/**
 * Files on the way out (docs/DAILY_DRIVER_PLAN.md §6): the chips under the
 * editor, one per draft attachment, with the name, the size, an "inline"
 * mark for an image the body references by `cid:`, and a remove button;
 * the total line ("3 files, 4.2 MB"); the paperclip; and the drop zone.
 *
 * The chips show what Rust stored: the composer runs the attachment
 * Actions and takes `attachments` from the draft they return, so a chip
 * never shows a file the draft does not have. Dropping files uses Tauri's
 * own drag-drop event, which carries paths (`getCurrentWebview().
 * onDragDropEvent`); the HTML5 drop event never sees a path, so in a
 * browser tab a dropped File stands in with a mock path. The highlight
 * follows the pointer over the composer in both.
 */
import { useEffect, useState, type RefObject } from 'react'
import { FileText, Image as ImageIcon, Paperclip, X } from 'lucide-react'
import type { DraftAttachment } from '@/bindings/DraftAttachment'
import { cx, fmtBytes } from '@/lib/format'
import { isTauri, log } from '@/lib/ipc'
import { attachmentsLine, isImageType } from '@/lib/outgoing'
import { Tip } from '@/components/ui/Tooltip'

export interface DroppedFiles {
  /** Real paths from the shell's drag-drop event. */
  paths?: string[]
  /** Browser files, which have no path; the caller gives them mock ones. */
  files?: File[]
}

/**
 * Highlight while files are dragged over `ref`, and the drop. Tauri reports
 * drags through its own event with physical window coordinates, so the
 * hook asks whether the point is over the composer; a browser tab uses the
 * HTML5 events on the element itself.
 */
export function useFileDrop(ref: RefObject<HTMLElement | null>, onDrop: (d: DroppedFiles) => void, enabled = true): boolean {
  const [over, setOver] = useState(false)
  useEffect(() => {
    if (!enabled) return
    const el = ref.current
    if (!el) return
    let unlisten: (() => void) | null = null
    let cancelled = false
    if (isTauri) {
      void (async () => {
        try {
          const { getCurrentWebview } = await import('@tauri-apps/api/webview')
          const webview = getCurrentWebview()
          const scale = await webview.window.scaleFactor()
          const inside = (p: { x: number; y: number }) => {
            const r = el.getBoundingClientRect()
            const x = p.x / scale
            const y = p.y / scale
            return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
          }
          const un = await webview.onDragDropEvent((ev) => {
            const e = ev.payload
            if (e.type === 'leave') setOver(false)
            else if (e.type === 'enter' || e.type === 'over') setOver(inside(e.position))
            else if (e.type === 'drop') {
              setOver(false)
              if (inside(e.position) && e.paths.length) onDrop({ paths: e.paths })
            }
          })
          if (cancelled) un()
          else unlisten = un
        } catch (err) {
          log('warn', 'ui', `drag-drop listener failed: ${String((err as Error)?.message ?? err)}`)
        }
      })()
    }
    const onDragOver = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes('Files')) return
      e.preventDefault()
      e.dataTransfer.dropEffect = 'copy'
      setOver(true)
    }
    const onDragLeave = (e: DragEvent) => {
      if (e.relatedTarget instanceof Node && el.contains(e.relatedTarget)) return
      setOver(false)
    }
    const onHtmlDrop = (e: DragEvent) => {
      const files = Array.from(e.dataTransfer?.files ?? [])
      if (!files.length) return
      e.preventDefault()
      setOver(false)
      onDrop({ files })
    }
    el.addEventListener('dragover', onDragOver)
    el.addEventListener('dragleave', onDragLeave)
    el.addEventListener('drop', onHtmlDrop)
    return () => {
      cancelled = true
      unlisten?.()
      el.removeEventListener('dragover', onDragOver)
      el.removeEventListener('dragleave', onDragLeave)
      el.removeEventListener('drop', onHtmlDrop)
    }
  }, [ref, onDrop, enabled])
  return over
}

export function ComposerAttachments({ attachments, onRemove, disabledReason, className }: { attachments: DraftAttachment[]; onRemove: (a: DraftAttachment) => void; disabledReason: string | null; className?: string }) {
  const line = attachmentsLine(attachments)
  if (!attachments.length) return null
  return (
    <div className={cx('flex flex-wrap items-center gap-2', className)}>
      <ul className="flex flex-wrap gap-1.5" aria-label="Attachments to send">
        {attachments.map((a) => {
          const Icon = isImageType(a.mimeType) ? ImageIcon : a.mimeType === 'application/pdf' ? FileText : Paperclip
          return (
            <li key={a.id} className="flex items-center gap-1.5 rounded border border-line bg-sand px-2 py-0.5 text-xs selectable" title={`${a.mimeType} · ${fmtBytes(a.sizeBytes)}${a.source.kind === 'forwarded' ? ' · from the forwarded message' : ''}`}>
              <Icon className="size-3 shrink-0 text-clay" aria-hidden />
              <span className="font-medium">{a.filename}</span>
              <span className="text-clay">{fmtBytes(a.sizeBytes)}</span>
              {a.inlineCid ? (
                <Tip text="Shown in the body where you placed it">
                  <span className="rounded border border-line px-1 text-[10px] leading-4 text-clay">inline</span>
                </Tip>
              ) : null}
              {a.source.kind === 'forwarded' ? <span className="text-[10px] text-clay">fwd</span> : null}
              <button type="button" onClick={() => !disabledReason && onRemove(a)} aria-label={`Remove ${a.filename}`} aria-disabled={disabledReason ? true : undefined} title={disabledReason ?? 'Remove (Undo in the toast)'} className={cx('rounded p-0.5 text-clay', disabledReason ? 'cursor-not-allowed opacity-50' : 'hover:bg-sand-2 hover:text-ink')}>
                <X className="size-3" aria-hidden />
              </button>
            </li>
          )
        })}
      </ul>
      {line ? <span className="text-xs text-clay">{line}</span> : null}
    </div>
  )
}
