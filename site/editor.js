import { Decoration, EditorView, keymap, lineNumbers, highlightActiveLine, placeholder } from '@codemirror/view'
import { EditorState } from '@codemirror/state'
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { autocompletion, completeAnyWord, completeFromList, snippetCompletion } from '@codemirror/autocomplete'
import { syntaxHighlighting, HighlightStyle, bracketMatching } from '@codemirror/language'
import { linter, setDiagnostics, lintGutter } from '@codemirror/lint'
import { tags } from '@lezer/highlight'

import { accordLanguage, types } from './language.js'
import { cursorHelp } from './help.js'

const { language, keywords } = accordLanguage(ACCORD_KEYWORDS)
const highlight = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--keyword)', fontWeight: '600' },
  { tag: tags.typeName, color: 'var(--type)' },
  { tag: [tags.number, tags.string], color: 'var(--literal)' },
  { tag: tags.comment, color: 'var(--muted)', fontStyle: 'italic' },
])
// Whole clauses with fields to fill: Tab moves to the next field.
const snippets = [
  ['fn', 'fn ${name}(${n}: ${i32}) -> ${i32}\n    ensures ${result == n}\n{\n    ${n}\n}', 'A function with a contract'],
  ['requires', 'requires ${condition}', 'What callers must guarantee'],
  ['ensures', 'ensures ${result == 0}', 'What the result guarantees for every allowed input'],
  ['example', 'example ${name}(${n}: ${input}) == ${expected}', 'One input and its expected result, run on every check'],
  ['intent', 'intent "${What it should do, in plain words}"', 'The purpose, for readers. Never checked'],
  ['decide', 'decide {\n    | ${condition} => ${value}\n    | otherwise => ${fallback}\n}', 'A decision table: the first matching row wins'],
].map(([label, template, info]) => snippetCompletion(template, { label, info, type: 'keyword', detail: 'clause', boost: 1 }))
const complete = completeFromList([
  ...snippets,
  ...Array.from(keywords, label => ({ label, type: 'keyword' })).filter(k => !snippets.some(s => s.label === k.label)),
  ...Array.from(types, label => ({ label, type: 'type' })),
])

export function createEditor(parent, doc, edited, help) {
  const view = new EditorView({
    parent, doc, extensions: [
      EditorView.cspNonce.of(document.querySelector('script[src="/app.js"]').nonce),
      // Include diagnostic styles from the first render so the static
      // stylesheet hash stays valid when Accord supplies its findings.
      linter(null),
      EditorView.lineWrapping,
      // A touch jump leaves the keyboard closed, so there is no native
      // selection to paint until the reader starts editing.
      EditorView.decorations.compute(['selection', 'doc'], state => {
        const { from, to } = state.selection.main
        return from >= to ? Decoration.none
          : Decoration.set([Decoration.mark({ class: 'cm-target' }).range(from, to)])
      }),
      cursorHelp(help),
      placeholder('Write or paste Accord code here…'),
      EditorView.contentAttributes.of({ 'aria-label': 'Accord source', 'aria-keyshortcuts': 'F1', autocapitalize: 'off' }),
      EditorState.tabSize.of(4), language, syntaxHighlighting(highlight),
      lineNumbers(), highlightActiveLine(), history(), bracketMatching(), lintGutter(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      autocompletion({ override: [complete, completeAnyWord] }),
      EditorView.updateListener.of(update => { if (update.docChanged) edited() }),
    ],
  })
  function visit(touch) {
    if (touch) parent.focus({ preventScroll: true })
    else view.focus()
    if (matchMedia('(max-width: 560px)').matches) parent.scrollIntoView({ block: 'center' })
  }
  return {
    destroy: () => view.destroy(),
    text: () => view.state.doc.toString(),
    replace: source => view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: source },
      selection: { anchor: 0 },
    }),
    reveal({ line, column, old, replacement }, event, apply = false) {
      if (!event && view.hasFocus) return
      const from = view.state.doc.line(line).from + column
      const to = from + old.length
      if (view.state.sliceDoc(from, to) !== old) return
      view.dispatch({
        changes: apply ? { from, to, insert: replacement } : undefined,
        selection: { anchor: from, head: apply ? from + replacement.length : to },
        effects: EditorView.scrollIntoView(from, { x: 'center', y: 'center' }),
      })
      if (event) visit(event.pointerType === 'touch')
    },
    diagnostics(items) {
      const markers = items.filter(item => item.line > 0 && item.line <= view.state.doc.lines)
        .map(item => {
          const { from, to } = view.state.doc.line(item.line)
          return { from, to, message: item.message, severity: item.severity }
        })
      view.dispatch(setDiagnostics(view.state, markers))
    },
    jump(number, event) {
      const line = view.state.doc.line(number)
      view.dispatch({ selection: { anchor: line.from, head: line.to },
        effects: EditorView.scrollIntoView(line.from, { y: 'center' }) })
      visit(event.pointerType === 'touch')
    },
  }
}
