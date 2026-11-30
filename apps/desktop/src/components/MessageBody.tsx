/**
 * HTML mail renders in a sandboxed srcdoc iframe with scripts and same-origin
 * disabled (§58). The Rust sanitizer runs first; this side blocks remote
 * images by default (a "Load remote images (N)" control restores them),
 * neutralises links inside the frame, and lists the links below with an
 * allow-list (http, https, mailto) so nothing navigates from inside mail.
 *
 * Inline images (`cid:` parts) come from the `inline_images` read as data:
 * URIs, fetched only when the HTML references one, and are swapped in at
 * display time; a `cid:` the message has no part for keeps its alt text.
 */
import { useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { ExternalLink, ImageOff } from 'lucide-react'
import { Button } from './ui/Button'
import { inlineImages, qk } from '@/lib/api'
import { openExternal } from '@/lib/ipc'

export interface PreparedHtml {
  html: string
  remoteImages: number
  links: { href: string; text: string; allowed: boolean }[]
}

const ALLOWED_SCHEMES = ['http:', 'https:', 'mailto:']

const CID = /^cid:/i

/** True when the HTML references an inline part, so the read is only made for mail that has one. */
export function hasInlineImages(source: string): boolean {
  return /\bsrc\s*=\s*["']?\s*cid:/i.test(source)
}

/** The content id a `cid:` source names, without the angle brackets some clients keep, lower-cased for the lookup. */
function contentIdOf(src: string): string {
  let id = src.replace(CID, '').trim()
  try {
    id = decodeURIComponent(id)
  } catch {
    /* keep it as written */
  }
  return id.replace(/^<|>$/g, '').toLowerCase()
}

export interface PrepareOptions {
  /** The quoted original (`blockquote.riddle_quote`, Gmail's `.gmail_quote`) sits behind a "···" disclosure, as the composer shows it. */
  collapseQuotes?: boolean
}

/** `inline` maps content ids (as the message's parts name them) to data: URIs. */
export function prepareHtml(source: string, loadRemote: boolean, inline: Record<string, string> = {}, opts: PrepareOptions = {}): PreparedHtml {
  const doc = new DOMParser().parseFromString(source, 'text/html')
  if (opts.collapseQuotes) {
    // No script runs in the frame, so the disclosure is the one control that works there.
    doc.querySelectorAll('blockquote.riddle_quote, blockquote.gmail_quote, div.gmail_quote').forEach((q) => {
      if (q.closest('details.riddle_collapsed')) return
      const details = doc.createElement('details')
      details.className = 'riddle_collapsed'
      const summary = doc.createElement('summary')
      summary.textContent = '···'
      summary.setAttribute('title', 'Show the quoted message')
      q.replaceWith(details)
      details.appendChild(summary)
      details.appendChild(q)
    })
  }
  const byId = new Map(Object.entries(inline).map(([id, uri]) => [id.replace(/^<|>$/g, '').toLowerCase(), uri]))
  let remoteImages = 0
  doc.querySelectorAll('script, iframe, object, embed, form, base, meta[http-equiv]').forEach((el) => el.remove())
  doc.querySelectorAll('*').forEach((el) => {
    for (const attr of Array.from(el.attributes)) {
      if (/^on/i.test(attr.name)) el.removeAttribute(attr.name)
    }
  })
  doc.querySelectorAll('img, [style*="url("]').forEach((el) => {
    const src = el.getAttribute('src') ?? ''
    if (CID.test(src)) {
      const uri = byId.get(contentIdOf(src))
      if (uri) el.setAttribute('src', uri)
    } else if (/^(https?:)?\/\//i.test(src)) {
      remoteImages += 1
      if (!loadRemote) {
        el.setAttribute('data-riddle-src', src)
        el.setAttribute('alt', el.getAttribute('alt') || 'remote image blocked')
        el.removeAttribute('src')
        el.setAttribute('style', 'display:inline-block;min-width:16px;min-height:16px;background:#eee;border:1px dashed #bbb')
      }
    } else if (src && !/^(data:|cid:|asset:)/i.test(src)) {
      el.removeAttribute('src')
    }
    const style = el.getAttribute('style')
    if (style && /url\(/i.test(style) && !loadRemote) el.setAttribute('style', style.replace(/url\([^)]*\)/gi, 'none'))
  })
  const links: PreparedHtml['links'] = []
  doc.querySelectorAll('a[href]').forEach((a) => {
    const href = a.getAttribute('href') ?? ''
    let allowed = false
    try {
      allowed = ALLOWED_SCHEMES.includes(new URL(href, 'https://invalid.local/').protocol) && !/^javascript:/i.test(href)
    } catch {
      allowed = false
    }
    if (!links.some((l) => l.href === href)) links.push({ href, text: (a.textContent ?? '').trim().slice(0, 80), allowed })
    a.removeAttribute('href')
    a.setAttribute('title', href)
    a.setAttribute('style', `${a.getAttribute('style') ?? ''};text-decoration:underline;color:#7c2d12;cursor:default`)
  })
  const csp = `default-src 'none'; img-src data: cid: asset:${loadRemote ? ' https: http:' : ''}; style-src 'unsafe-inline'; font-src data:`
  const head = `<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><style>body{margin:0;padding:12px;font:14px/1.5 -apple-system,system-ui,sans-serif;color:#1c1917;background:#fff;word-break:break-word}img{max-width:100%}pre{white-space:pre-wrap}details.riddle_collapsed>summary{display:inline-block;list-style:none;cursor:default;margin:6px 0;padding:0 8px;border-radius:9px;background:#e7e5e4;color:#57534e;font-size:12px;line-height:16px}details.riddle_collapsed>summary::-webkit-details-marker{display:none}details.riddle_collapsed blockquote{margin:6px 0;padding-left:10px;border-left:2px solid #d6d3d1;color:#57534e}div.riddle_signature{margin-top:1em}div.riddle_attribution{margin-top:.75em;color:#57534e}</style>`
  const body = doc.body?.innerHTML ?? ''
  return { html: `<!doctype html><html><head>${head}</head><body>${body}</body></html>`, remoteImages, links }
}


/** `maxHeight` caps the frame: a preview pane wants less than the full page. */
export function MessageBody({ html, text, digId, messageId, maxHeight = 1200, collapseQuotes = false }: { html: string | null; text: string | null; digId: string; messageId: string; maxHeight?: number; collapseQuotes?: boolean }) {
  const [loadRemote, setLoadRemote] = useState(false)
  const wantsInline = !!html && hasInlineImages(html)
  const inline = useQuery({ queryKey: qk.inlineImages(digId, messageId), queryFn: () => inlineImages(digId, messageId), enabled: wantsInline, staleTime: Infinity, retry: false })
  const prepared = useMemo(() => (html ? prepareHtml(html, loadRemote, inline.data ?? {}, { collapseQuotes }) : null), [html, loadRemote, inline.data, collapseQuotes])
  if (!prepared) {
    return <pre className="whitespace-pre-wrap rounded border border-line bg-paper p-4 font-sans text-sm leading-6 selectable">{text ?? <span className="text-clay">This message has no body yet. It will be fetched with the next sync.</span>}</pre>
  }
  const lines = (text ?? html ?? '').split('\n').length
  const height = Math.min(maxHeight, Math.max(220, lines * 22 + 80))
  return (
    <div className="flex flex-col gap-2 selectable">
      {prepared.remoteImages > 0 ? (
        <div className="flex items-center gap-2 rounded border border-line bg-sand px-2 py-1 text-xs text-ink-2">
          <ImageOff className="size-3.5 shrink-0" aria-hidden />
          {loadRemote ? (
            <span>Remote images loaded for this message.</span>
          ) : (
            <>
              <span>Remote images blocked: the sender cannot see that you opened this.</span>
              <Button size="sm" variant="ghost" onClick={() => setLoadRemote(true)}>
                Load remote images ({prepared.remoteImages})
              </Button>
            </>
          )}
        </div>
      ) : null}
      <iframe
        title="Message body (sandboxed)"
        sandbox=""
        referrerPolicy="no-referrer"
        srcDoc={prepared.html}
        className="w-full rounded border border-line bg-white"
        style={{ height }}
      />
      {prepared.links.length ? (
        <details className="text-xs">
          <summary className="cursor-default text-ink-2">Links in this message ({prepared.links.length})</summary>
          <ul className="mt-1 flex flex-col gap-0.5">
            {prepared.links.map((l) => (
              <li key={l.href} className="flex items-center gap-2">
                {l.allowed ? (
                  <button type="button" className="inline-flex items-center gap-1 text-ochre hover:underline" onClick={() => openExternal(l.href)} aria-label={`Open ${l.href} in your browser`}>
                    <ExternalLink className="size-3" />
                    {l.text || l.href}
                  </button>
                ) : (
                  <span className="text-clay" title="Blocked: not http, https or mailto">
                    {l.text || l.href} (blocked)
                  </span>
                )}
                <span className="truncate text-clay mono">{l.href}</span>
              </li>
            ))}
          </ul>
        </details>
      ) : null}
    </div>
  )
}
