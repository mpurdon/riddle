/**
 * What the composer knows about a draft's HTML without the editor: the
 * marker blocks Rust owns, a text approximation, paste cleaning and the
 * From default. Rust assembles the draft on every save (the sanitizer, the
 * signature, the attribution and the quote live in `riddle_mail::compose`);
 * nothing here inserts any of those. The client only needs to recognise
 * them so an autosave that brought them does not move the cursor, and to
 * take the signature out again when the person chooses "None".
 */
import type { Address } from '@/bindings/Address'
import type { Dig } from '@/bindings/Dig'
import type { Message } from '@/bindings/Message'

/** The classes Rust puts on the blocks it assembles; the selector matches the quote Gmail's own replies carry too. */
export const MARKER_SELECTOR = 'div.riddle_signature, div.riddle_attribution, blockquote.riddle_quote, blockquote.gmail_quote, div.gmail_quote'
export const SIGNATURE_SELECTOR = 'div.riddle_signature'
export const QUOTE_CLASSES = ['riddle_quote', 'gmail_quote']

const parse = (html: string): Document => new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html')

/** The HTML without the blocks Rust assembles: the person's own words, for comparing one autosave with the next. */
export function stripMarkerBlocks(html: string): string {
  const doc = parse(html)
  doc.querySelectorAll(MARKER_SELECTOR).forEach((el) => el.remove())
  return doc.body.innerHTML
}

export function hasMarkerBlocks(html: string): boolean {
  return parse(html).querySelector(MARKER_SELECTOR) !== null
}

export function stripSignature(html: string): string {
  const doc = parse(html)
  doc.querySelectorAll(SIGNATURE_SELECTOR).forEach((el) => el.remove())
  return doc.body.innerHTML
}

/** Whitespace-insensitive equality of two HTML strings, so a reserialisation does not count as a change. */
export function sameHtml(a: string, b: string): boolean {
  const norm = (s: string) => s.replace(/\s+/g, ' ').replace(/> </g, '><').trim()
  return norm(a) === norm(b)
}

/**
 * Whether the draft Rust returned should replace what the editor shows:
 * only when it brought a marker block the sent HTML lacked (the quote on
 * a reply's first save, the signature) and the words are otherwise the
 * same. Every other autosave leaves the editor alone, so the cursor stays.
 */
export function shouldAdoptReturnedHtml(sent: string, returned: string | null): boolean {
  if (returned === null) return false
  if (!hasMarkerBlocks(returned)) return false
  if (sameHtml(sent, returned)) return false
  return sameHtml(stripMarkerBlocks(sent), stripMarkerBlocks(returned))
}

/**
 * A plain-text approximation of HTML for the client's own uses (the
 * signature's `text`, the Plain text toggle's starting point). The
 * authority for a draft's `bodyText` is Rust's `text_of_html`.
 */
export function htmlToText(html: string): string {
  const doc = parse(html)
  const out: string[] = []
  const walk = (node: Node, prefix = ''): void => {
    if (node.nodeType === Node.TEXT_NODE) {
      out.push((node.textContent ?? '').replace(/\s+/g, ' '))
      return
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return
    const el = node as HTMLElement
    const tag = el.tagName.toLowerCase()
    if (tag === 'br') {
      out.push('\n')
      return
    }
    if (tag === 'a') {
      const href = el.getAttribute('href')
      const text = (el.textContent ?? '').trim()
      out.push(href && href !== text ? `${text} <${href}>` : text)
      return
    }
    if (tag === 'img') {
      out.push(el.getAttribute('alt') ?? '')
      return
    }
    if (tag === 'ul' || tag === 'ol') {
      let n = 0
      Array.from(el.children).forEach((li) => {
        n += 1
        out.push(`${prefix}${tag === 'ol' ? `${n}. ` : '- '}`)
        Array.from(li.childNodes).forEach((c) => walk(c, `${prefix}  `))
        out.push('\n')
      })
      out.push('\n')
      return
    }
    if (tag === 'blockquote') {
      const inner: string[] = []
      const save = out.length
      Array.from(el.childNodes).forEach((c) => walk(c))
      inner.push(...out.splice(save))
      const quoted = inner
        .join('')
        .trim()
        .split('\n')
        .map((l) => `> ${l}`)
        .join('\n')
      out.push(`${quoted}\n\n`)
      return
    }
    const block = ['p', 'div', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'pre', 'li', 'tr'].includes(tag)
    Array.from(el.childNodes).forEach((c) => walk(c, prefix))
    if (block) out.push('\n\n')
  }
  Array.from(doc.body.childNodes).forEach((c) => walk(c))
  return out
    .join('')
    .split('\n')
    .map((l) => l.replace(/[ \t]+$/g, ''))
    .join('\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim()
}

const escape = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

/** Plain text back into paragraphs, for the Plain text toggle going the other way. */
export function textToHtml(text: string): string {
  return text
    .split(/\n{2,}/)
    .map((p) => `<p>${escape(p).replace(/\n/g, '<br>')}</p>`)
    .join('')
}

/**
 * Pasted HTML keeps its structure and loses what mail should not carry:
 * fonts, colours, sizes, classes, and anything that could run. Rust
 * sanitizes again on save; this keeps the editor's own document clean so
 * what the person sees while typing is what will be sent.
 */
export function cleanPastedHtml(html: string): string {
  const doc = parse(html)
  doc.querySelectorAll('script, style, meta, link, iframe, object, embed, form, input, button, svg').forEach((el) => el.remove())
  doc.querySelectorAll('*').forEach((el) => {
    for (const attr of Array.from(el.attributes)) {
      const n = attr.name.toLowerCase()
      if (n === 'style' || n === 'class' || n === 'color' || n === 'face' || n === 'size' || n === 'bgcolor' || n === 'id' || n.startsWith('on') || n.startsWith('data-')) el.removeAttribute(attr.name)
    }
  })
  // Headings become bold lines: mail has no heading levels worth keeping.
  doc.querySelectorAll('h1, h2, h3, h4, h5, h6').forEach((h) => {
    const p = doc.createElement('p')
    const strong = doc.createElement('strong')
    while (h.firstChild) strong.appendChild(h.firstChild)
    p.appendChild(strong)
    h.replaceWith(p)
  })
  doc.querySelectorAll('font, span').forEach((el) => {
    const parent = el.parentNode
    if (!parent) return
    while (el.firstChild) parent.insertBefore(el.firstChild, el)
    parent.removeChild(el)
  })
  return doc.body.innerHTML
}

const EMAIL_RE = /^[^\s@<>,;]+@[^\s@<>,;]+\.[^\s@<>,;]+$/

export function isValidEmail(s: string): boolean {
  return EMAIL_RE.test(s.trim())
}

/** "Name <email>" or a bare address into an Address; null when there is no address in it. */
export function parseAddress(s: string): Address | null {
  const t = s.trim().replace(/[,;]+$/, '')
  if (!t) return null
  const m = /^(.*?)\s*<([^>]+)>$/.exec(t)
  const email = (m ? m[2] : t).trim()
  if (!isValidEmail(email)) return null
  const name = m ? m[1].replace(/^"|"$/g, '').trim() : ''
  return { email, name: name || null }
}

export const sameAddress = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase()

/** The account's primary and every alias, as the From picker lists them. */
export function ownAddresses(dig: Pick<Dig, 'email' | 'name' | 'aliases'>): Address[] {
  return [{ email: dig.email, name: dig.name }, ...(dig.aliases ?? []).map((a) => ({ email: a.email, name: a.name }))]
}

/**
 * The From a reply defaults to: the address the original was sent to when
 * that is one of the account's, else the primary (null). A `from` is only
 * ever an alias; the primary is "no from".
 */
export function defaultFrom(dig: Pick<Dig, 'email' | 'aliases'>, original: Pick<Message, 'to' | 'cc'> | null): Address | null {
  if (!original) return null
  const aliases = dig.aliases ?? []
  for (const a of [...original.to, ...original.cc]) {
    if (sameAddress(a.email, dig.email)) return null
    const alias = aliases.find((x) => sameAddress(x.email, a.email))
    if (alias) return { email: alias.email, name: alias.name }
  }
  return null
}

/** True when `from` is the primary (null) or one of the account's aliases; anything else Rust refuses with `invalid`. */
export function isOwnFrom(dig: Pick<Dig, 'email' | 'aliases'>, from: Address | null): boolean {
  if (!from) return true
  if (sameAddress(from.email, dig.email)) return true
  return (dig.aliases ?? []).some((a) => sameAddress(a.email, from.email))
}
