import { activateHover, closeHoverTooltips, hoverTooltip, keymap, EditorView } from '@codemirror/view'
import { syntaxTree } from '@codemirror/language'

// Short readings of the reference, independent of the current proof state.
export const glossary = new Map([
  ['fn', ['/syntax#declarations', 'Defines a function. The type after the arrow tells you what it returns.']],
  ['pub', ['/syntax#declarations', 'Makes this declaration available to other packages.']],
  ['example', ['/syntax#declarations', 'Runs one concrete case and compares its result with the expected value.']],
  ['intent', ['/contracts#clauses', 'The author describes the goal in words. Accord checks the written contract, not this description.']],
  ['requires', ['/contracts#clauses', 'A condition the caller must meet before calling the function.']],
  ['ensures', ['/contracts#clauses', 'A condition the function must satisfy whenever it returns for permitted inputs.']],
  ['result', ['/contracts#clauses', 'The value returned by this function.']],
  ['implies', ['/expressions#how-operators-group', 'If the left side is true, the right side must also be true. If the left side is false, the condition holds either way.']],
  ['and', ['/expressions#how-operators-group', 'Both conditions must be true.']],
  ['or', ['/expressions#how-operators-group', 'At least one condition must be true.']],
  ['not', ['/expressions#how-operators-group', 'Reverses a condition. True becomes false and false becomes true.']],
  ['Bool', ['/types#types-and-values', 'A value that is either true or false.']],
  ['Text', ['/types#text', 'A sequence of characters.']],
  ['i32', ['/types#integers', 'A signed 32-bit integer. It can represent values from −2,147,483,648 to 2,147,483,647.']],
  ['i64', ['/types#integers', 'A signed 64-bit integer.']],
  ['u8', ['/types#integers', 'An integer from 0 to 255.']],
  ['List', ['/types#lists', 'An ordered collection of values of the same type.']],
  ['Set', ['/types#maps-and-sets', 'A collection of distinct values of the same type.']],
  ['Map', ['/types#maps-and-sets', 'A collection that associates keys with values.']],
  ['Bytes', ['/types#bytes', 'A sequence of bytes.']],
])

function close(view) {
  view.dispatch({ effects: closeHoverTooltips })
  view.focus()
}

function card(view, word, entry, focus, failure) {
  const dom = document.createElement('div')
  dom.className = 'word-help'
  const title = document.createElement('code')
  title.textContent = entry.signature ?? word
  dom.append(title)
  const explanation = entry.intent ?? entry.meaning
  if (explanation) {
    const text = document.createElement('p')
    if (entry.intent) {
      const label = document.createElement('strong')
      label.textContent = 'Author’s intent'
      text.append(label)
    }
    text.append(explanation)
    dom.append(text)
  }
  if (failure) {
    const witness = document.createElement('p')
    const label = document.createElement('strong')
    label.className = 'refuted'
    label.textContent = 'Postcondition refuted · line ' + failure.line
    witness.append(label, failure.witness)
    dom.append(witness)
  }
  const action = document.createElement(entry.line ? 'button' : 'a')
  if (entry.line) {
    action.textContent = 'Go to definition · line ' + entry.line
    action.onclick = () => {
      const line = view.state.doc.line(entry.line)
      view.dispatch({ selection: { anchor: line.from, head: line.to }, scrollIntoView: true,
        effects: closeHoverTooltips })
      view.focus()
    }
  } else {
    action.textContent = 'Reference ↗'
    action.href = entry.reference
    action.target = '_blank'
    action.rel = 'noopener'
  }
  dom.append(action)
  dom.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault()
      close(view)
    }
  })
  if (focus) queueMicrotask(() => { if (action.isConnected) action.focus({ preventScroll: true }) })
  return { dom }
}

export function cursorHelp({ analyze, refutation }) {
  let pending, controller, manual, opening
  async function lookup(view, pos, side, focus) {
    const { state } = view
    const { from, to, name } = syntaxTree(state).resolveInner(pos, side)
    if (!['keyword', 'typeName', 'variableName'].includes(name)) return null
    const word = state.sliceDoc(from, to)
    let entry
    if (glossary.has(word)) {
      const [reference, meaning] = glossary.get(word)
      entry = { reference, meaning }
    } else if (analyze) {
      if (!pending) {
        controller = new AbortController()
        pending = analyze(state.doc.toString(), controller.signal)
      }
      try {
        const index = await pending
        if (view.state.doc !== state.doc || !Object.hasOwn(index, word)) return null
        const line = state.doc.lineAt(from)
        entry = index[word]
        if (!entry.occurrences.some(([n, col]) => n === line.number && col === from - line.from)) return null
      } catch {
        if (view.state.doc === state.doc) pending = undefined
        return null
      }
    } else return null
    return { pos: from, end: to, above: true,
      create: () => card(view, word, entry, focus, entry.line && refutation(word, entry.line)) }
  }
  // On touch screens the cursor may land just after the click event.
  // Keep help open while the selection stays inside the same word.
  function leftWord(tr, tip) {
    const selection = tr.selection?.main
    return tr.docChanged || !!selection && (selection.from < tip.pos || selection.to > tip.end)
  }
  const help = hoverTooltip((view, pos, side) => manual ?? lookup(view, pos, side, false),
    { hideOn: leftWord })

  function open(view, pos, focus) {
    // CodeMirror restarts pending mouse hovers on view updates using the
    // last pointer location. Keep explicit requests tied to their cursor.
    const word = view.state.wordAt(pos)
    const side = word?.to === pos ? -1 : 1
    const request = opening = { pos: word?.from ?? pos, end: word?.to ?? pos }
    lookup(view, pos, side, focus).then(tip => {
      if (opening !== request) return
      opening = undefined
      if (!tip || (focus && !view.hasFocus)) return
      manual = tip
      activateHover(view, pos, side, { tooltip: help, until: tr => leftWord(tr, tip) })
      manual = undefined
    })
    return true
  }
  return [
    help,
    EditorView.updateListener.of(update => {
      if (opening && update.transactions.some(tr => leftWord(tr, opening))) opening = undefined
      if (update.docChanged) {
        controller?.abort()
        pending = undefined
      }
    }),
    keymap.of([
      { key: 'F1', run: view => open(view, view.state.selection.main.head, true) },
      { key: 'Escape', run(view) {
        if (!opening && !view.state.field(help.active).length) return false
        opening = undefined
        close(view)
        return true
      } },
    ]),
    EditorView.domEventHandlers({
      click(event, view) {
        if (event.pointerType !== 'touch') return false
        const pos = view.posAtCoords(event)
        if (pos !== null) open(view, pos, false)
        return false
      },
    }),
  ]
}
