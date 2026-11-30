/**
 * Inline images: a `cid:` source becomes the part's data: URI (angle
 * brackets and case ignored), one the message has no part for is left as
 * it was, with its alt, and the read is only wanted when there is a `cid:`.
 */
import { describe, expect, it } from 'vitest'
import { hasInlineImages, prepareHtml } from './MessageBody'

const PNG = 'data:image/png;base64,iVBORw0KGgo='

function sources(html: string): string[] {
  const doc = new DOMParser().parseFromString(html, 'text/html')
  return [...doc.querySelectorAll('img')].map((img) => img.getAttribute('src') ?? '')
}

describe('prepareHtml with inline images', () => {
  it('rewrites a cid: source to the given data URI and leaves an unknown one alone', () => {
    const html = '<p><img src="cid:logo@example.com" alt="Logo"> <img src="cid:missing@example.com" alt="Missing"></p>'
    const out = prepareHtml(html, false, { '<logo@example.com>': PNG })
    expect(sources(out.html)).toEqual([PNG, 'cid:missing@example.com'])
    expect(out.html).toContain('alt="Missing"')
    expect(out.remoteImages).toBe(0)
  })

  it('matches a content id without regard to case or angle brackets', () => {
    const out = prepareHtml('<img src="cid:<Sketch@Site.example>">', false, { 'sketch@site.example': PNG })
    expect(sources(out.html)).toEqual([PNG])
  })

  it('only wants the inline read when the HTML names a cid:', () => {
    expect(hasInlineImages('<img src="cid:x@y">')).toBe(true)
    expect(hasInlineImages("<img src='cid:x@y'>")).toBe(true)
    expect(hasInlineImages('<img src="https://a.example/x.png">')).toBe(false)
    expect(hasInlineImages('<p>cid:x@y</p>')).toBe(false)
  })
})
