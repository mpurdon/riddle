/**
 * The formatted editor (docs/DAILY_DRIVER_PLAN.md §5): TipTap over
 * ProseMirror with StarterKit, Link, Underline, Placeholder and Image. A
 * small toolbar, no font or colour pickers; markdown-style input rules
 * while typing; pasted HTML keeps its structure and loses fonts, colours
 * and classes (Rust sanitizes again on save).
 *
 * The editor never writes the signature, the attribution or the quote:
 * Rust assembles those on every save. It only has to keep them when they
 * come back in the saved draft, so two block nodes carry the marker
 * classes through a round trip, and a quote with one of them renders
 * collapsed behind "···", editable when expanded. The signature editor in
 * Settings uses the same setup with inline images allowed.
 */
import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState, type ReactNode } from 'react'
import { Bold, Code, Italic, Link2, List, ListOrdered, Quote, RemoveFormatting, Underline as UnderlineIcon } from 'lucide-react'
import { EditorContent, Node, NodeViewContent, NodeViewWrapper, ReactNodeViewRenderer, mergeAttributes, useEditor, wrappingInputRule, type Editor, type ReactNodeViewProps } from '@tiptap/react'
import StarterKit from '@tiptap/starter-kit'
import Link from '@tiptap/extension-link'
import Underline from '@tiptap/extension-underline'
import Placeholder from '@tiptap/extension-placeholder'
import Image from '@tiptap/extension-image'
import { QUOTE_CLASSES, cleanPastedHtml } from '@/lib/compose'
import { cx } from '@/lib/format'
import { keysLabel } from '@/lib/shortcuts'
import { Button } from '@/components/ui/Button'
import { Input } from '@/components/ui/Field'

/** The editors on screen, for tests and the dev bridge; the DOM alone gives no way back to the instance. */
export const liveEditors = new Set<Editor>()

/** What a blockquote carries so Rust's marker survives the round trip; a quote the person writes has no class. */
const classAttribute = {
  class: {
    default: null as string | null,
    parseHTML: (el: HTMLElement) => el.getAttribute('class'),
    renderHTML: (attrs: { class?: string | null }) => (attrs.class ? { class: attrs.class } : {}),
  },
}

function QuoteView({ node }: ReactNodeViewProps) {
  const cls = (node.attrs as { class?: string | null }).class ?? null
  const collapsible = !!cls && QUOTE_CLASSES.some((c) => cls.split(/\s+/).includes(c))
  const [open, setOpen] = useState(!collapsible)
  if (!collapsible) {
    return (
      <NodeViewWrapper as="div" className="riddle-quote-wrap">
        <NodeViewContent<'blockquote'> as="blockquote" className="riddle-quote" />
      </NodeViewWrapper>
    )
  }
  return (
    <NodeViewWrapper as="div" className="riddle-quote-wrap" data-collapsed={open ? undefined : 'true'}>
      <button
        type="button"
        contentEditable={false}
        aria-expanded={open}
        aria-label={open ? 'Hide the quoted message' : 'Show the quoted message'}
        title={open ? 'Hide the quoted message' : 'Show the quoted message; it can be edited'}
        className="riddle-quote-toggle my-1 inline-flex h-4 items-center rounded-full bg-sand-2 px-2 text-xs leading-none text-ink-2 hover:bg-line"
        onClick={() => setOpen((o) => !o)}
      >
        ···
      </button>
      <NodeViewContent<'blockquote'> as="blockquote" className={cx('riddle-quote riddle-quote-collapsible', !open && 'hidden')} />
    </NodeViewWrapper>
  )
}

/** StarterKit's blockquote with a class attribute and the collapsed view. */
const QuoteBlock = Node.create({
  name: 'blockquote',
  group: 'block',
  content: 'block+',
  defining: true,
  addAttributes: () => classAttribute,
  parseHTML: () => [{ tag: 'blockquote' }],
  renderHTML: ({ HTMLAttributes }) => ['blockquote', mergeAttributes(HTMLAttributes), 0],
  addCommands() {
    return {
      toggleBlockquote:
        () =>
        ({ commands }) =>
          commands.toggleWrap(this.name),
    }
  },
  addKeyboardShortcuts() {
    return { 'Mod-Shift-b': () => this.editor.commands.toggleBlockquote() }
  },
  addInputRules() {
    return [wrappingInputRule({ find: /^\s*>\s$/, type: this.type })]
  },
  addNodeView: () => ReactNodeViewRenderer(QuoteView),
})

declare module '@tiptap/react' {
  interface Commands<ReturnType> {
    blockquote: { toggleBlockquote: () => ReturnType }
  }
}

/** `div.riddle_signature`, `div.riddle_attribution` and Gmail's quote wrapper, kept as blocks so Rust finds them again. */
const MarkedBlock = Node.create({
  name: 'markedBlock',
  group: 'block',
  content: 'block+',
  defining: true,
  addAttributes: () => classAttribute,
  parseHTML: () => [{ tag: 'div.riddle_signature' }, { tag: 'div.riddle_attribution' }, { tag: 'div.gmail_quote' }],
  renderHTML: ({ HTMLAttributes }) => ['div', mergeAttributes(HTMLAttributes), 0],
})

export interface RichEditorHandle {
  getHTML: () => string
  /** Replace the document without an update event; `focusEnd` puts the cursor after the new content. */
  setHTML: (html: string, opts?: { focusEnd?: boolean }) => void
  focus: () => void
  insertImage: (src: string, alt?: string) => void
  isEmpty: () => boolean
  editor: Editor | null
}

export interface RichEditorProps {
  initialHtml: string
  onChange?: (html: string) => void
  placeholder?: string
  ariaLabel: string
  autoFocus?: boolean
  /** A pasted image file: inserted as a data: URL (the signature) or refused with a note (the composer, until M4). */
  images: 'inline' | 'note'
  className?: string
  minHeightClass?: string
  /** Rendered at the right end of the toolbar. */
  toolbarEnd?: ReactNode
}

/** The HTML of an empty document. */
export const EMPTY_HTML = '<p></p>'

export const RichEditor = forwardRef<RichEditorHandle, RichEditorProps>(function RichEditor({ initialHtml, onChange, placeholder, ariaLabel, autoFocus, images, className, minHeightClass = 'min-h-48', toolbarEnd }, ref) {
  const [note, setNote] = useState<string | null>(null)
  const [linkOpen, setLinkOpen] = useState(false)
  const [linkHref, setLinkHref] = useState('')
  const onChangeRef = useRef(onChange)
  onChangeRef.current = onChange
  const imagesRef = useRef(images)
  imagesRef.current = images

  const editor = useEditor({
    extensions: [
      StarterKit.configure({ blockquote: false, link: false, underline: false, heading: false, codeBlock: false, horizontalRule: false }),
      QuoteBlock,
      MarkedBlock,
      Link.configure({ openOnClick: false, autolink: true, defaultProtocol: 'https', HTMLAttributes: { rel: null, target: null } }),
      Underline,
      Placeholder.configure({ placeholder: placeholder ?? '' }),
      Image.configure({ allowBase64: true, inline: true }),
    ],
    content: initialHtml || EMPTY_HTML,
    autofocus: autoFocus ? 'end' : false,
    shouldRerenderOnTransaction: true,
    editorProps: {
      attributes: { spellcheck: 'true', 'aria-label': ariaLabel, role: 'textbox', 'aria-multiline': 'true', class: cx('riddle-editor prose-mail focus:outline-none px-3 py-2 text-sm leading-6 selectable', minHeightClass) },
      transformPastedHTML: (html) => cleanPastedHtml(html),
      handlePaste: (view, event) => {
        const files = Array.from(event.clipboardData?.files ?? []).filter((f) => f.type.startsWith('image/'))
        if (!files.length) return false
        if (imagesRef.current === 'note') {
          // The webview cannot write a pasted image to disk and the shell has no command for it yet; the paperclip's Insert image takes a file.
          setNote('Pasted images arrive later; use the paperclip’s “Insert image inline…” to place an image file')
          return true
        }
        for (const f of files) {
          const reader = new FileReader()
          reader.onload = () => {
            const src = typeof reader.result === 'string' ? reader.result : null
            if (src) view.dispatch(view.state.tr.replaceSelectionWith(view.state.schema.nodes.image.create({ src, alt: f.name })))
          }
          reader.readAsDataURL(f)
        }
        return true
      },
    },
    onUpdate: ({ editor: e }) => onChangeRef.current?.(e.getHTML()),
  })

  useEffect(() => {
    if (!editor) return
    liveEditors.add(editor)
    return () => {
      liveEditors.delete(editor)
    }
  }, [editor])

  useImperativeHandle(
    ref,
    () => ({
      editor,
      getHTML: () => editor?.getHTML() ?? EMPTY_HTML,
      setHTML: (html, opts) => {
        if (!editor) return
        editor.commands.setContent(html || EMPTY_HTML, { emitUpdate: false })
        if (opts?.focusEnd) editor.commands.focus('end')
      },
      focus: () => editor?.commands.focus(),
      insertImage: (src, alt) => void editor?.chain().focus().setImage({ src, alt }).run(),
      isEmpty: () => !editor || editor.isEmpty,
    }),
    [editor],
  )

  const openLink = useCallback(() => {
    if (!editor) return
    setLinkHref((editor.getAttributes('link').href as string | undefined) ?? '')
    setLinkOpen(true)
  }, [editor])
  const applyLink = () => {
    if (!editor) return
    const href = linkHref.trim()
    if (href) editor.chain().focus().extendMarkRange('link').setLink({ href: /^[a-z]+:/i.test(href) ? href : `https://${href}` }).run()
    else editor.chain().focus().extendMarkRange('link').unsetLink().run()
    setLinkOpen(false)
  }

  // ⌘K is the link here, not the palette: handled on the way up so the
  // page's listener never sees it while the cursor is in the editor.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === 'k') {
      e.preventDefault()
      e.stopPropagation()
      openLink()
    }
  }

  const mod = keysLabel('mod+b')[0].slice(0, -1)
  const tool = (id: string, label: string, keys: string | null, icon: ReactNode, active: boolean, onClick: () => void, disabledReason: string | null = null) => (
    <Button key={id} size="sm" variant="ghost" aria-pressed={active} aria-label={label} title={keys ? `${label} (${keys})` : label} icon={icon} disabledReason={disabledReason} className={cx('px-1.5', active && 'bg-sand text-ink')} onMouseDown={(e) => e.preventDefault()} onClick={onClick} />
  )
  const e = editor
  return (
    <div className={cx('flex flex-col rounded-md border border-line bg-paper focus-within:border-ochre', className)} onKeyDown={onKeyDown}>
      <div role="toolbar" aria-label="Formatting" className="flex flex-wrap items-center gap-0.5 border-b border-line px-1 py-0.5">
        {tool('bold', 'Bold', `${mod}B`, <Bold />, !!e?.isActive('bold'), () => void e?.chain().focus().toggleBold().run())}
        {tool('italic', 'Italic', `${mod}I`, <Italic />, !!e?.isActive('italic'), () => void e?.chain().focus().toggleItalic().run())}
        {tool('underline', 'Underline', `${mod}U`, <UnderlineIcon />, !!e?.isActive('underline'), () => void e?.chain().focus().toggleUnderline().run())}
        {tool('link', 'Link', `${mod}K`, <Link2 />, !!e?.isActive('link'), openLink)}
        <span className="mx-0.5 h-4 w-px bg-line" aria-hidden />
        {tool('bullets', 'Bulleted list', null, <List />, !!e?.isActive('bulletList'), () => void e?.chain().focus().toggleBulletList().run())}
        {tool('numbers', 'Numbered list', null, <ListOrdered />, !!e?.isActive('orderedList'), () => void e?.chain().focus().toggleOrderedList().run())}
        {tool('quote', 'Quote', `${mod}⇧B`, <Quote />, !!e?.isActive('blockquote'), () => void e?.chain().focus().toggleBlockquote().run())}
        {tool('code', 'Inline code', `${mod}E`, <Code />, !!e?.isActive('code'), () => void e?.chain().focus().toggleCode().run())}
        <span className="mx-0.5 h-4 w-px bg-line" aria-hidden />
        {tool('clear', 'Clear formatting', null, <RemoveFormatting />, false, () => void e?.chain().focus().unsetAllMarks().clearNodes().run())}
        {toolbarEnd ? <span className="ml-auto flex items-center gap-1">{toolbarEnd}</span> : null}
      </div>
      {linkOpen ? (
        <div role="group" aria-label="Link address" className="flex items-center gap-1 border-b border-line bg-sand/60 px-2 py-1">
          <Input
            autoFocus
            value={linkHref}
            onChange={(ev) => setLinkHref(ev.target.value)}
            placeholder="https://…"
            aria-label="Link address"
            className="h-6 flex-1 py-0 text-xs"
            onKeyDown={(ev) => {
              if (ev.key === 'Enter') {
                ev.preventDefault()
                applyLink()
              } else if (ev.key === 'Escape') {
                ev.preventDefault()
                ev.stopPropagation()
                setLinkOpen(false)
                e?.commands.focus()
              }
            }}
          />
          <Button size="sm" variant="primary" onClick={applyLink} title="Apply the link (Enter); an empty address removes it">
            {linkHref.trim() ? 'Link' : 'Remove link'}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => setLinkOpen(false)} title="Keep the text as it is (Esc)">
            Cancel
          </Button>
        </div>
      ) : null}
      <EditorContent editor={editor} className="flex-1 overflow-auto" />
      {note ? (
        <div role="status" className="flex items-center justify-between border-t border-line px-3 py-1 text-xs text-ink-2">
          <span>{note}</span>
          <button type="button" className="text-clay hover:text-ink" onClick={() => setNote(null)} aria-label="Dismiss the note">
            ×
          </button>
        </div>
      ) : null}
    </div>
  )
})
