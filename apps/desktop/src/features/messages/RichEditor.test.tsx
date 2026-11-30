/**
 * The editor on its own: the toolbar reads the selection, the marker
 * blocks Rust assembles survive a round trip, and pasted HTML loses its
 * fonts and colours.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { cleanPastedHtml, shouldAdoptReturnedHtml, stripSignature } from '@/lib/compose'
import { RichEditor, liveEditors } from './RichEditor'

afterEach(() => cleanup())

const editor = () => [...liveEditors][liveEditors.size - 1]

describe('the rich editor', () => {
  it('shows Bold pressed when the cursor is inside bold text, and not outside it', async () => {
    render(<RichEditor initialHtml="<p><strong>bold words</strong> plain words</p>" ariaLabel="Message body" images="note" />)
    await waitFor(() => expect(liveEditors.size).toBeGreaterThan(0))
    const bold = screen.getByRole('button', { name: 'Bold' })
    editor().commands.setTextSelection(3)
    await waitFor(() => expect(bold.getAttribute('aria-pressed')).toBe('true'))
    editor().commands.setTextSelection(15)
    await waitFor(() => expect(bold.getAttribute('aria-pressed')).toBe('false'))
  })

  it('keeps the signature and the collapsed quote Rust assembled through a round trip', async () => {
    const html = '<p>Hello</p><div class="riddle_signature"><p>Me</p></div><div class="riddle_attribution"><p>On Monday, Priya wrote:</p></div><blockquote class="riddle_quote"><p>the original</p></blockquote>'
    render(<RichEditor initialHtml={html} ariaLabel="Message body" images="note" />)
    await waitFor(() => expect(liveEditors.size).toBeGreaterThan(0))
    const out = editor().getHTML()
    expect(out).toContain('class="riddle_signature"')
    expect(out).toContain('class="riddle_attribution"')
    expect(out).toContain('<blockquote class="riddle_quote">')
    // The quote starts folded behind "···" and opens on request.
    const toggle = screen.getByRole('button', { name: 'Show the quoted message' })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(stripSignature(out)).not.toContain('riddle_signature')
  })

  it('adopts the saved HTML only when it brought a marker block the editor lacked', () => {
    const typed = '<p>Thanks, Priya.</p>'
    const assembled = '<p>Thanks, Priya.</p><div class="riddle_signature"><p>Me</p></div><blockquote class="riddle_quote"><p>orig</p></blockquote>'
    expect(shouldAdoptReturnedHtml(typed, assembled)).toBe(true)
    expect(shouldAdoptReturnedHtml(assembled, assembled)).toBe(false)
    expect(shouldAdoptReturnedHtml('<p>Thanks, Priya. More.</p>', assembled)).toBe(false)
    expect(shouldAdoptReturnedHtml(typed, null)).toBe(false)
  })

  it('pasted HTML keeps lists and loses fonts, colours and classes', () => {
    const out = cleanPastedHtml('<h2 style="color:red">Title</h2><ul class="x"><li><font color="red" face="Arial">one</font></li><li><span style="font-size:30px">two</span></li></ul>')
    expect(out).toBe('<p><strong>Title</strong></p><ul><li>one</li><li>two</li></ul>')
  })
})
