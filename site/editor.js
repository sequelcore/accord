import { EditorView, keymap, lineNumbers, highlightActiveLine } from '@codemirror/view'
import { EditorState } from '@codemirror/state'
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { autocompletion, completeAnyWord, completeFromList } from '@codemirror/autocomplete'
import { syntaxHighlighting, HighlightStyle, bracketMatching } from '@codemirror/language'
import { setDiagnostics, lintGutter } from '@codemirror/lint'
import { tags } from '@lezer/highlight'

import { accordLanguage, types } from './language.js'

const { language, keywords } = accordLanguage(ACCORD_KEYWORDS)
const highlight = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--keyword)', fontWeight: '600' },
  { tag: tags.typeName, color: 'var(--type)' },
  { tag: [tags.number, tags.string], color: 'var(--literal)' },
  { tag: tags.comment, color: 'var(--muted)', fontStyle: 'italic' },
])
const complete = completeFromList([
  ...Array.from(keywords, label => ({ label, type: 'keyword' })),
  ...Array.from(types, label => ({ label, type: 'type' })),
])

export function createEditor(parent, doc, edited) {
  const view = new EditorView({
    parent, doc, extensions: [
      EditorView.cspNonce.of(document.querySelector('script[nonce]').nonce),
      EditorView.contentAttributes.of({ 'aria-label': 'Accord source', autocapitalize: 'off' }),
      EditorState.tabSize.of(4), language, syntaxHighlighting(highlight),
      lineNumbers(), highlightActiveLine(), history(), bracketMatching(), lintGutter(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      autocompletion({ override: [complete, completeAnyWord] }),
      EditorView.updateListener.of(update => { if (update.docChanged) edited() }),
    ],
  })
  return {
    text: () => view.state.doc.toString(),
    replace: source => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: source } }),
    diagnostics(items) {
      const markers = items.filter(item => item.line > 0 && item.line <= view.state.doc.lines)
        .map(item => {
          const { from, to } = view.state.doc.line(item.line)
          return { from, to, message: item.message, severity: item.severity }
        })
      view.dispatch(setDiagnostics(view.state, markers))
    },
    jump(number) {
      const line = view.state.doc.line(number)
      view.dispatch({ selection: { anchor: line.from, head: line.to }, scrollIntoView: true })
      view.focus()
    },
  }
}
