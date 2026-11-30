/**
 * The mock's stand-in for `riddle_mail::compose`: it assembles a draft on
 * every save the way Rust does (the signature once, the attribution and
 * quote once on a reply, `bodyText` derived from the HTML) and ranks
 * recipient suggestions over the fixture's correspondents, so the composer
 * behaves in `pnpm dev` as it does against the core.
 */
import type { Address } from '@/bindings/Address'
import type { Draft } from '@/bindings/Draft'
import type { Recipient } from '@/bindings/Recipient'
import { htmlToText, textToHtml } from '../compose'
import { fmtDateTime } from '../format'
import { ME, iso } from './fixtures'
import { err } from './queries'
import { nextId, type MockState } from './state'

function parse(html: string): Document {
  return new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html')
}

/** The composer allowlist, roughly: no scripts, styles, classes except the markers, no remote images. */
function sanitize(html: string): string {
  const doc = parse(html)
  doc.querySelectorAll('script, style, iframe, object, embed, form, meta, link').forEach((el) => el.remove())
  doc.querySelectorAll('*').forEach((el) => {
    for (const attr of Array.from(el.attributes)) {
      const n = attr.name.toLowerCase()
      if (n.startsWith('on') || n === 'style' || n === 'id') el.removeAttribute(attr.name)
      if (n === 'class' && !/^(riddle_signature|riddle_attribution|riddle_quote|gmail_quote)$/.test(attr.value)) el.removeAttribute(attr.name)
    }
    if (el.tagName === 'IMG') {
      const src = el.getAttribute('src') ?? ''
      if (!/^(data:image\/|cid:)/i.test(src)) el.remove()
    }
  })
  return doc.body.innerHTML
}

/**
 * The draft as Rust stores it: the client's words sanitized, the signature
 * once (or taken out for `none`), the quoted original once for a reply,
 * and the text part derived. A `from` that is not the account's is refused.
 */
export function assembleDraft(state: MockState, digId: string, input: Partial<Draft>, existing: Draft | null): Draft {
  const dig = state.digs.find((d) => d.id === digId)
  if (!dig) throw err('not_found', 'Dig not found')
  // A scheduled draft is frozen until the send is cancelled, as Rust refuses it.
  if (existing?.sendAt) throw err('invalid', 'this draft is scheduled; cancel the send to change it')
  const from = input.from === undefined ? (existing?.from ?? null) : input.from
  if (from && from.email.toLowerCase() !== dig.email.toLowerCase() && !dig.aliases.some((a) => a.email.toLowerCase() === from.email.toLowerCase())) {
    throw err('invalid', `${from.email} is not an address this account can send as`)
  }
  const plainText = input.plainText ?? existing?.plainText ?? false
  const signature = input.signature ?? existing?.signature ?? 'account'
  const inReplyTo = input.inReplyTo === undefined ? (existing?.inReplyTo ?? null) : input.inReplyTo
  const threadId = input.threadId === undefined ? (existing?.threadId ?? null) : input.threadId
  let bodyHtml: string | null = null
  let bodyText = input.bodyText ?? existing?.bodyText ?? ''
  if (!plainText) {
    const doc = parse(sanitize(input.bodyHtml ?? existing?.bodyHtml ?? textToHtml(bodyText)))
    doc.querySelectorAll('div.riddle_signature').forEach((el) => {
      if (signature === 'none') el.remove()
    })
    if (signature === 'account' && dig.signature && !doc.querySelector('div.riddle_signature')) {
      const sig = doc.createElement('div')
      sig.className = 'riddle_signature'
      sig.innerHTML = sanitize(dig.signature.html)
      // Above the quote on a reply, at the end on new mail.
      const quote = doc.querySelector('div.riddle_attribution') ?? doc.querySelector('blockquote.riddle_quote')
      if (quote) doc.body.insertBefore(sig, quote)
      else doc.body.appendChild(sig)
    }
    const original = inReplyTo && threadId ? state.messages.find((m) => m.id === inReplyTo) : null
    if (original && !doc.querySelector('blockquote.riddle_quote')) {
      const attribution = doc.createElement('div')
      attribution.className = 'riddle_attribution'
      attribution.textContent = `On ${fmtDateTime(original.date)}, ${original.from.name ?? original.from.email} wrote:`
      const quote = doc.createElement('blockquote')
      quote.className = 'riddle_quote'
      quote.innerHTML = original.bodyHtml ? sanitize(original.bodyHtml) : textToHtml(original.bodyText ?? original.snippet)
      doc.body.appendChild(attribution)
      doc.body.appendChild(quote)
    }
    bodyHtml = doc.body.innerHTML
    bodyText = htmlToText(bodyHtml)
  }
  return {
    id: existing?.id ?? nextId(state, 'draft'),
    digId,
    providerId: existing?.providerId ?? null,
    threadId,
    inReplyTo,
    to: input.to ?? existing?.to ?? [],
    cc: input.cc ?? existing?.cc ?? [],
    bcc: input.bcc ?? existing?.bcc ?? [],
    subject: input.subject ?? existing?.subject ?? '',
    bodyText,
    bodyHtml,
    plainText,
    from,
    signature,
    // A forward carries the original's files as `forwarded` references on create; an update never touches them (the attachment Actions do).
    attachments: existing?.attachments ?? (input.attachments ?? []).map((a) => ({ ...a, id: a.id || nextId(state, 'att'), inlineCid: a.inlineCid ?? null })),
    sendAt: existing?.sendAt ?? null,
    sending: false,
    updatedAt: iso(new Date()),
  }
}

interface Tally {
  email: string
  name: string | null
  from: number
  to: number
  last: string
  warned: boolean
}

/**
 * Everyone the fixture has written to or heard from, ranked the way Rust
 * ranks People: people you write to first, then senders, then recency;
 * the account's own addresses left out; a sender who failed
 * authentication or was marked Contamination still offered, with a warning.
 */
export function suggestRecipients(state: MockState, q: string, digId: string | null, limit = 8): Recipient[] {
  const own = new Set(Object.values(ME).map((a) => a.email.toLowerCase()))
  for (const d of state.digs) {
    own.add(d.email.toLowerCase())
    for (const a of d.aliases) own.add(a.email.toLowerCase())
  }
  const tally = new Map<string, Tally>()
  const bump = (a: Address, dir: 'from' | 'to', date: string, warned: boolean) => {
    const key = a.email.toLowerCase()
    if (own.has(key)) return
    const t = tally.get(key) ?? { email: a.email, name: a.name, from: 0, to: 0, last: date, warned: false }
    t[dir] += 1
    if (a.name && !t.name) t.name = a.name
    if (date > t.last) t.last = date
    t.warned ||= warned
    tally.set(key, t)
  }
  for (const m of state.messages) {
    if (digId && m.digId !== digId) continue
    const auth = m.headers.authentication
    const warned = auth.dmarc === 'fail' || auth.spf === 'fail' || state.classifications.get(m.id)?.disposition?.kind === 'contamination'
    if (m.isSent) [...m.to, ...m.cc].forEach((a) => bump(a, 'to', m.date, false))
    else bump(m.from, 'from', m.date, warned)
  }
  const needle = q.trim().toLowerCase()
  const score = (t: Tally) => (t.to > 0 ? 1_000_000 : 0) + t.to * 1000 + t.from
  const gloss = (t: Tally) => {
    const when = `last ${relativeDays(t.last)}`
    if (t.to > 0) return `wrote to them ${t.to === 1 ? 'once' : `${t.to} times`}, ${when}`
    return `never written to; ${t.from === 1 ? '1 message' : `${t.from} messages`} from them, ${when}`
  }
  return [...tally.values()]
    .filter((t) => !needle || t.email.toLowerCase().includes(needle) || (t.name ?? '').toLowerCase().includes(needle))
    .sort((a, b) => score(b) - score(a) || b.last.localeCompare(a.last))
    .slice(0, limit)
    .map((t) => ({ email: t.email, name: t.name, gloss: gloss(t), ...(t.warned ? { warning: 'Mail from this address failed authentication or was marked Contamination' } : {}) }))
}

function relativeDays(at: string): string {
  const days = Math.round((Date.now() - new Date(at).getTime()) / 86_400_000)
  if (days <= 0) return 'today'
  if (days === 1) return 'yesterday'
  if (days < 30) return `${days} days ago`
  const months = Math.round(days / 30)
  return months === 1 ? 'a month ago' : `${months} months ago`
}

export function getDraft(state: MockState, digId: string, draftId: string): Draft {
  const d = state.drafts.find((x) => x.id === draftId && x.digId === digId)
  if (!d) throw err('not_found', 'draft not found')
  return d
}
