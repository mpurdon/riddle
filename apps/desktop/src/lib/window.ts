/**
 * Two Mac habits the message page keeps (docs/DAILY_DRIVER_PLAN.md §10):
 * ⌘P prints the message and ⌘O opens it in its own window.
 *
 * Print asks the body's sandboxed iframe to print itself, so the sheet
 * shows the mail and not the chrome around it; without a frame (a text
 * body) the page prints. A second window is a Tauri `WebviewWindow` on the
 * message route; the shell's capability must allow
 * `core:webview:allow-create-webview-window`, which the client cannot grant
 * itself, so a refusal falls back to the main window, with a toast saying
 * the permission is pending. A browser tab opens the route in a new tab.
 */
import { isTauri, log } from './ipc'
import { toast } from './stores'

/** The sandboxed body frame under `root` (the page, the preview pane), if one is mounted. */
function bodyFrame(root: ParentNode = document): HTMLIFrameElement | null {
  return root.querySelector<HTMLIFrameElement>('iframe[title="Message body (sandboxed)"]')
}

/** Print the message body's frame, else the page. */
export function printMessage(root: ParentNode = document): void {
  const w = bodyFrame(root)?.contentWindow
  if (w && typeof w.print === 'function') {
    try {
      w.print()
      return
    } catch (e) {
      log('warn', 'ui', `frame print failed: ${String((e as Error)?.message ?? e)}`)
    }
  }
  window.print()
}

/** The hash route a message lives at; the second window and the browser tab both open it. */
export const messageRoute = (digId: string, messageId: string) => `/message/${digId}/${messageId}`

/** The URL the current page is served from, with a different hash route. */
function routeUrl(route: string): string {
  const u = new URL(window.location.href)
  u.hash = `#${route}`
  return u.toString()
}

/**
 * Open the message in its own window. Resolves to how it opened: a new
 * window, a browser tab, or `'here'` when the shell refused and the caller
 * should navigate the main window instead.
 */
export async function openMessageWindow(digId: string, messageId: string, title: string): Promise<'window' | 'tab' | 'here'> {
  const route = messageRoute(digId, messageId)
  if (!isTauri) {
    const opened = typeof window.open === 'function' ? window.open(routeUrl(route), '_blank', 'width=900,height=720') : null
    return opened ? 'tab' : 'here'
  }
  try {
    const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow')
    const label = `message-${messageId.replace(/[^a-zA-Z0-9_-]/g, '_')}`
    const existing = await WebviewWindow.getByLabel(label)
    if (existing) {
      await existing.setFocus()
      return 'window'
    }
    const win = new WebviewWindow(label, { url: `/#${route}`, title, width: 900, height: 720, minWidth: 560, minHeight: 400 })
    await new Promise<void>((resolve, reject) => {
      void win.once('tauri://created', () => resolve())
      void win.once('tauri://error', (e) => reject(new Error(String((e as { payload?: unknown }).payload ?? 'window refused'))))
    })
    return 'window'
  } catch (e) {
    log('warn', 'ui', `message window refused: ${String((e as Error)?.message ?? e)}`)
    toast('Opened here instead', { kind: 'info', body: 'A separate window needs a shell permission that is still pending; Back returns to the list.' })
    return 'here'
  }
}
