/**
 * What the composer knows about files on the way out and about sending
 * later (docs/DAILY_DRIVER_PLAN.md §6, §8), without the components: the
 * Gmail size limit mirrored so Send can be disabled with the same reason
 * Rust refuses with, the total line under the chips, the Send later dates,
 * the file picker (the dialog plugin in Tauri; fixed mock paths in a
 * browser tab and in tests, where no file has a path), and the words a
 * scheduled draft is described with.
 */
import type { DraftAttachment } from '@/bindings/DraftAttachment'
import { fmtBytes, plural } from './format'
import { isTauri, log } from './ipc'

/** Gmail's limit on a message's attachments, as `riddle_mail` enforces it. */
export const ATTACHMENT_LIMIT_BYTES = 25 * 1024 * 1024

/** Over this a send shows upload progress rather than going quietly. */
export const PROGRESS_FROM_BYTES = 5 * 1024 * 1024

export const attachmentsTotal = (list: Pick<DraftAttachment, 'sizeBytes'>[]): number => list.reduce((n, a) => n + Number(a.sizeBytes), 0)

/** The reason Send is off, in Rust's words ("Attachments total 31.0 MB; Gmail's limit is 25 MB"), or null within the limit. */
export function overLimitReason(list: Pick<DraftAttachment, 'sizeBytes'>[]): string | null {
  const total = attachmentsTotal(list)
  return total > ATTACHMENT_LIMIT_BYTES ? `Attachments total ${fmtBytes(total)}; Gmail's limit is 25 MB` : null
}

/** "3 files, 4.2 MB" under the chips; null with nothing attached. */
export function attachmentsLine(list: Pick<DraftAttachment, 'sizeBytes'>[]): string | null {
  if (!list.length) return null
  return `${plural(list.length, 'file')}, ${fmtBytes(attachmentsTotal(list))}`
}

/** Where a browser tab or a test "picks" files from; the shell never sees these. */
export const MOCK_FILES = ['/tmp/riddle-mock/Documents/harbor-plan.pdf', '/tmp/riddle-mock/Pictures/site-photo.jpg']

/** The user's choice of files for the paperclip, or an empty list when they cancelled. */
export async function chooseFiles(): Promise<string[]> {
  if (!isTauri) return MOCK_FILES
  try {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const picked = await open({ multiple: true, directory: false, title: 'Attach files' })
    return Array.isArray(picked) ? picked : picked ? [picked] : []
  } catch (e) {
    log('warn', 'ui', `file dialog failed: ${String((e as Error)?.message ?? e)}`)
    return []
  }
}

/** The path a file dropped in a browser tab stands in for: there is no real one outside the shell. */
export const mockDropPath = (filename: string) => `/tmp/riddle-mock/Dropped/${filename}`

const basename = (path: string) => path.split(/[\\/]/).pop() ?? path

const MIME_BY_EXT: Record<string, string> = {
  pdf: 'application/pdf',
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  txt: 'text/plain',
  csv: 'text/csv',
  zip: 'application/zip',
  doc: 'application/msword',
  docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  xls: 'application/vnd.ms-excel',
  xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
}

/** A filename and type for a path, so the chip can show them before Rust answers; Rust is the authority. */
export function fileHints(path: string): { filename: string; mimeType: string } {
  const filename = basename(path)
  const ext = filename.includes('.') ? filename.slice(filename.lastIndexOf('.') + 1).toLowerCase() : ''
  return { filename, mimeType: MIME_BY_EXT[ext] ?? 'application/octet-stream' }
}

export const isImageType = (mimeType: string) => mimeType.toLowerCase().startsWith('image/')

// ---------------------------------------------------------------------------
// Send later

/** Tomorrow morning and Monday morning, both 08:00 local, as the Send later menu offers them. */
export function sendLaterOptions(now = new Date()): { id: 'tomorrow' | 'monday'; label: string; sendAt: string }[] {
  const at = (dayOffset: number) => {
    const d = new Date(now)
    d.setDate(d.getDate() + dayOffset)
    d.setHours(8, 0, 0, 0)
    return d.toISOString()
  }
  const dow = now.getDay()
  const toMonday = (8 - dow) % 7 || 7
  return [
    { id: 'tomorrow', label: 'Tomorrow morning (8:00)', sendAt: at(1) },
    { id: 'monday', label: 'Monday morning (8:00)', sendAt: at(toMonday) },
  ]
}

/** "Tue 09:00", "Tue 3 Nov, 09:00" when further than a week out: how the Outbox and the toast name a send time. */
export function fmtSendAt(iso: string, now = new Date()): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })
  const days = (d.getTime() - now.getTime()) / 86_400_000
  if (days < 6.5 && days > -1) return `${d.toLocaleDateString([], { weekday: 'short' })} ${time}`
  return `${d.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' })}, ${time}`
}

/** "Sending in 10 s" within a minute, else "Scheduled for Tue 09:00". */
export function scheduledTitle(sendAt: string, now = new Date()): string {
  const ms = new Date(sendAt).getTime() - now.getTime()
  if (ms < 90_000) return `Sending in ${Math.max(1, Math.round(ms / 1000))} s`
  return `Scheduled for ${fmtSendAt(sendAt, now)}`
}

/** The `datetime-local` value for a date, in local time, to the minute. */
export function toLocalInput(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}

/** A `datetime-local` value back into an instant; null when empty or unparseable. */
export function fromLocalInput(v: string): string | null {
  if (!v) return null
  const d = new Date(v)
  return Number.isNaN(d.getTime()) ? null : d.toISOString()
}

/** The options the Undo send setting offers; 0 is off. */
export const UNDO_SEND_CHOICES = [0, 5, 10, 20, 30] as const

export const undoSendLabel = (seconds: number) => (seconds === 0 ? 'Off' : `${seconds} s`)
