/**
 * What the attachment chips need besides the commands: the two native
 * pickers (the dialog plugin in Tauri, a fixed Downloads path in a browser
 * tab and in tests), the sentence the Spoil / Contamination confirmation
 * says, and which attachments get a thumbnail.
 */
import type { AttachmentMeta } from '@/bindings/AttachmentMeta'
import type { Disposition } from '@/bindings/Disposition'
import { isTauri, log } from './ipc'
import { dispositionLabel } from './selectors'

export const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform)

/** Where a browser tab or a test "saves" to; the shell never sees it. */
export const MOCK_DOWNLOADS = '/tmp/riddle-mock/Downloads'

/** The user's choice of file for Save…, or null when they cancelled. */
export async function chooseSavePath(filename: string): Promise<string | null> {
  if (!isTauri) return `${MOCK_DOWNLOADS}/${filename}`
  try {
    const { save } = await import('@tauri-apps/plugin-dialog')
    return await save({ defaultPath: filename, title: `Save ${filename}` })
  } catch (e) {
    log('warn', 'ui', `save dialog failed: ${String((e as Error)?.message ?? e)}`)
    return null
  }
}

/** The user's choice of folder for Save all…, or null when they cancelled. */
export async function chooseDirectory(): Promise<string | null> {
  if (!isTauri) return MOCK_DOWNLOADS
  try {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const picked = await open({ directory: true, multiple: false, title: 'Save all attachments to…' })
    return typeof picked === 'string' ? picked : null
  } catch (e) {
    log('warn', 'ui', `folder dialog failed: ${String((e as Error)?.message ?? e)}`)
    return null
  }
}

/** Open (not Quick Look, not Save) asks first from Spoil or Contamination: the file may be the point of the message. */
export function needsOpenConfirmation(d: Disposition | null | undefined): boolean {
  return d?.kind === 'spoil' || d?.kind === 'contamination'
}

/** "Riddle decided this message is Contamination (phishing). Open invoice.pdf anyway?" */
export function openAnywayText(d: Disposition, reason: string | null | undefined, filename: string): string {
  const why = reason?.trim().replace(/\.+$/, '')
  return `Riddle decided this message is ${dispositionLabel(d)}${why ? ` (${why})` : ''}. Open ${filename} anyway?`
}

const THUMBNAIL_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp'])

/** Raster images get a thumbnail once fetched; the same list the shell's `attachment_preview` accepts. */
export function canThumbnail(a: AttachmentMeta): boolean {
  return THUMBNAIL_TYPES.has(a.mimeType.toLowerCase())
}

export function isPdf(a: AttachmentMeta): boolean {
  return a.mimeType.toLowerCase() === 'application/pdf'
}

export function isImage(a: AttachmentMeta): boolean {
  return a.mimeType.toLowerCase().startsWith('image/')
}
