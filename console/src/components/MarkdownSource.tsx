import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { markdown, markdownLanguage } from '@codemirror/lang-markdown'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import {
  Annotation,
  Compartment,
  EditorSelection,
  EditorState,
  Transaction,
} from '@codemirror/state'
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from '@codemirror/view'
import { tags } from '@lezer/highlight'

const sourceTheme = EditorView.theme({
  '&': {
    height: '100%',
    color: '#27344a',
    backgroundColor: '#fbfcfe',
  },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': {
    fontFamily: "'JetBrains Mono', 'Noto Sans SC', monospace",
    fontSize: '13px',
    lineHeight: '22px',
    overscrollBehavior: 'contain',
  },
  '.cm-content': { padding: '14px 0', caretColor: '#0866ff' },
  '.cm-line': { padding: '0 14px' },
  '.cm-gutters': {
    color: '#5a6b82',
    backgroundColor: '#f0f3f8',
    borderRight: '1px solid #e5e8ef',
    zIndex: '0',
  },
  '.cm-lineNumbers .cm-gutterElement': { minWidth: '38px', padding: '0 10px' },
  // CodeMirror draws selections behind the text, including the active line.
  '.cm-activeLine': { backgroundColor: '#0866ff12' },
  '.cm-activeLineGutter': { backgroundColor: '#eaf2ff' },
  '.cm-cursor': { borderLeftColor: '#0866ff' },
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground': {
    backgroundColor: '#cfe2ff',
  },
})

const markdownHighlight = HighlightStyle.define([
  { tag: tags.heading, class: 'markdown-token-heading' },
  { tag: tags.strong, color: '#38487c', fontWeight: '700' },
  { tag: tags.emphasis, color: '#654083', fontStyle: 'italic' },
  { tag: [tags.link, tags.url], color: '#0b5796', textDecoration: 'underline' },
  { tag: [tags.quote, tags.list], color: '#246952' },
  { tag: tags.monospace, color: '#963762' },
  { tag: [tags.meta, tags.processingInstruction, tags.comment], color: '#5a6b82' },
  { tag: tags.strikethrough, textDecoration: 'line-through' },
])

const selectLineText = EditorView.mouseSelectionStyle.of((view, event) => {
  if (
    event.button !== 0 ||
    event.detail !== 3 ||
    event.shiftKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey
  ) {
    return null
  }

  let start = view.posAtCoords({ x: event.clientX, y: event.clientY }, false)
  return {
    get(current) {
      const { doc } = view.state
      const first = doc.lineAt(start)
      const last = doc.lineAt(view.posAtCoords({ x: current.clientX, y: current.clientY }, false))
      return first.number <= last.number
        ? EditorSelection.single(first.from, last.to)
        : EditorSelection.single(first.to, last.from)
    },
    update(update) {
      if (update.docChanged) start = update.changes.mapPos(start)
    },
  }
})

const externalContent = Annotation.define<boolean>()

export default function MarkdownSource({
  value,
  label,
  disabled,
  onChange,
}: {
  value: string
  label: string
  disabled: boolean
  onChange: (content: string) => void
}) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView>(undefined)
  const [editability] = useState(() => new Compartment())
  const [initialContent] = useState(value)
  const changeContent = useEffectEvent((content: string) => onChange(content))

  useEffect(() => {
    const parent = host.current!
    const editor = new EditorView({
      parent,
      state: EditorState.create({
        doc: initialContent,
        extensions: [
          sourceTheme,
          markdown({ base: markdownLanguage, pasteURLAsLink: false, completeHTMLTags: false }),
          syntaxHighlighting(markdownHighlight),
          lineNumbers(),
          highlightActiveLine(),
          highlightActiveLineGutter(),
          selectLineText,
          drawSelection(),
          history(),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({
            'aria-label': label,
            'aria-multiline': 'true',
            spellcheck: 'false',
            autocapitalize: 'off',
          }),
          EditorView.updateListener.of((update) => {
            if (update.transactions.some((tr) => tr.docChanged && !tr.annotation(externalContent)))
              changeContent(update.state.doc.toString())
          }),
          editability.of([]),
        ],
      }),
    })
    view.current = editor
    if (parent.clientWidth) editor.focus()
    return () => {
      view.current = undefined
      editor.destroy()
    }
  }, [editability, initialContent, label])

  useEffect(() => {
    const editor = view.current
    if (!editor || editor.state.doc.toString() === value) return
    editor.dispatch({
      changes: { from: 0, to: editor.state.doc.length, insert: value },
      annotations: [externalContent.of(true), Transaction.addToHistory.of(false)],
    })
  }, [value])

  useEffect(() => {
    view.current?.dispatch({
      effects: editability.reconfigure([
        EditorState.readOnly.of(disabled),
        EditorView.editable.of(!disabled),
        EditorView.contentAttributes.of({ 'aria-readonly': String(disabled) }),
      ]),
    })
  }, [disabled, editability])

  return <div className="markdown-editor-host" ref={host} />
}
