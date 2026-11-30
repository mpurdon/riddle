/**
 * Shared test setup. The page tests drive real pages against the mocks
 * under jsdom, and the full suite runs them in parallel: a `waitFor` that
 * passes alone can miss the default one-second budget under load, which
 * looked like four flaky page tests. The budget is raised once here rather
 * than per assertion.
 */
import { configure } from '@testing-library/react'
import { vi } from 'vitest'

configure({ asyncUtilTimeout: 5_000 })

// jsdom lacks what Radix, the virtualiser and the tour probe for. One set of
// shims here, instead of a slightly different copy at the top of every page
// test.
class RO {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal('ResizeObserver', RO)
Element.prototype.scrollIntoView = vi.fn()
Element.prototype.scrollTo = vi.fn() as never
Element.prototype.hasPointerCapture = vi.fn(() => false) as never
Element.prototype.setPointerCapture = vi.fn() as never
Element.prototype.releasePointerCapture = vi.fn() as never
Object.defineProperty(HTMLElement.prototype, 'offsetHeight', { configurable: true, get: () => 600 })
Object.defineProperty(HTMLElement.prototype, 'offsetWidth', { configurable: true, get: () => 1200 })
window.matchMedia = ((q: string) => ({ matches: false, media: q, onchange: null, addListener: vi.fn(), removeListener: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(), dispatchEvent: vi.fn() })) as never
try {
  localStorage.setItem('riddle.tour.v1', 'done')
} catch {
  /* ignore */
}

// ProseMirror (the composer's editor) measures the selection to scroll it
// into view; jsdom lays nothing out, so the measurements answer zero.
const zeroRect = () => ({ x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, toJSON: () => ({}) })
const noRects = () => ({ length: 0, item: () => null, [Symbol.iterator]: function* () {} }) as unknown as DOMRectList
Range.prototype.getBoundingClientRect = zeroRect as never
Range.prototype.getClientRects = noRects as never
Element.prototype.getClientRects = noRects as never
if (!document.elementFromPoint) document.elementFromPoint = () => null
