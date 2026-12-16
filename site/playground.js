import { verify, describe, diagnosticText } from './verification.js'
import { createEditor } from './editor.js'

const $ = selector => document.querySelector(selector)
function evidence(receipt) {
  const rows = []
  for (const definition of receipt.definitions) {
    for (const item of definition.obligations ?? []) {
      const witness = Array.isArray(item.counterexample) ? item.counterexample
        .map(input => input.name + ' = ' + (input.source ?? JSON.stringify(input.value))).join(', ') : ''
      rows.push({ line: item.line, label: item.outcome, message: item.clause, witness,
        definition: definition.name, declarationLine: definition.line, kind: item.kind,
        severity: item.outcome === 'proved' ? null : 'error' })
    }
    for (const item of definition.examples ?? []) {
      rows.push({ line: item.line, label: item.run, message: item.text, witness: item.reason,
        severity: item.run === 'passed' ? null : 'error' })
    }
  }
  for (const d of receipt.diagnostics) {
    if (rows.some(row => row.severity && row.line === d.line) && !d.message) continue
    const { label, message } = diagnosticText(d, receipt)
    rows.push({ line: d.line, label, code: d.code, message,
      severity: d.severity === 'error' ? 'error' : 'warning' })
  }
  return rows.sort((a, b) => Number(!!b.severity) - Number(!!a.severity))
}

// Move the existing controls so the picker, live region and editor keep
// their state when the viewport changes.
function setupLayout(picker) {
  const phone = matchMedia('(max-width: 560px)')
  const more = $('.more')
  const trigger = more.querySelector('summary')
  const result = $('.result')
  const guide = $('#guide')
  function layout() {
    more.open = false
    const actions = [$('#share'), $('#reset')]
    if (phone.matches) {
      $('.more div').append(...actions)
      $('.panes').prepend($('.verdict'))
    } else {
      $('#check').before(...actions)
      result.prepend($('.verdict'))
    }
    placeGuide()
  }
  function placeGuide() {
    const option = picker.selectedOptions[0]
    if (phone.matches && !option.hasAttribute('data-challenge') && option.value !== 'shared') {
      $('.howto summary').after(guide)
    } else {
      $('.toolbar').after(guide)
    }
  }
  layout()
  phone.addEventListener('change', layout)
  more.addEventListener('keydown', event => {
    if (event.key === 'Escape' && more.open) {
      more.open = false
      trigger.focus()
    }
  })
  document.addEventListener('click', event => {
    if (!more.open || trigger.contains(event.target)) return
    if (more.contains(event.target)) trigger.focus({ preventScroll: true })
    more.open = false
  })
  more.addEventListener('focusout', event => {
    if (event.relatedTarget && !more.contains(event.relatedTarget)) more.open = false
  })
  $('#details').onclick = () => {
    result.focus({ preventScroll: true })
    result.scrollIntoView({ block: 'start' })
  }
  return placeGuide
}

async function start() {
  window.addEventListener('hashchange', () => location.reload())
  const status = $('#status')
  const summary = $('#summary')
  const output = $('#output')
  const notice = $('#notice')
  const button = $('#check')
  const picker = $('#program')
  const details = $('#details')
  const placeGuide = setupLayout(picker)
  const shared = new URLSearchParams(location.hash.slice(1)).get('src')
  const id = new URLSearchParams(location.search).get('example') ?? picker.dataset.fault
  const examples = await (await fetch('/examples.json')).json()
  const sharedHash = location.hash
  const sources = new Map([['new', examples[picker.dataset.starter] ?? '']])
  for (const option of picker.options) {
    if (option.value !== 'new') sources.set(option.value, examples[option.value])
  }
  let selected = shared === null ? id : 'shared'
  if (!sources.has(selected)) {
    const source = shared ?? (/^\d+$/.test(id) && examples[id])
    if (!source || new TextEncoder().encode(source).length > 16384) {
      status.textContent = 'Invalid program. Open an example from the reference.'
      return
    }
    const option = new Option(shared !== null ? 'Shared program' : 'Reference example', selected)
    option.dataset.hint = shared !== null ? 'Review this program before selecting Check.' : 'Edit this example from the Accord reference.'
    picker.add(option)
    sources.set(selected, source)
  }
  const analyze = $('[data-checker="browser"]') && (async (source, signal) => {
    const { declarations } = await import('./wasm/verify.js')
    return declarations(source, signal)
  })
  let findings = []
  const help = { analyze,
    refutation: (name, line) => findings.find(row => row.definition === name &&
      row.declarationLine === line && row.kind === 'postcondition' && row.label === 'refuted' && row.witness),
  }
  const drafts = new Map()
  let editor, trusted
  const repair = $('#repair')
  const explanation = $('#explanation')
  const proof = $('#proof')
  let timer, active
  function openProgram(key) {
    clearTimeout(timer)
    active?.abort()
    if (editor) {
      drafts.set(selected, editor.text())
      editor.destroy()
    }
    selected = picker.value = key
    const initial = sources.get(key)
    trusted = key !== 'shared'
    notice.textContent = ''
    delete notice.dataset.tone
    $('#guide').textContent = picker.selectedOptions[0].dataset.hint
    placeGuide()
    button.disabled = false
    // Check stands out only when a check is waiting on the reader.
    button.classList.toggle('primary', !trusted)
    proof.open = false
    editor = createEditor($('#source'), drafts.get(key) ?? initial, edited, help)
    if (trusted) check(true)
    else clear('Review shared code before checking.')
  }
  function clear(message, busy = false) {
    findings = []
    details.hidden = true
    status.setAttribute('aria-busy', String(busy))
    status.textContent = message
    delete status.dataset.standing
    output.textContent = ''
    summary.replaceChildren()
    explanation.replaceChildren()
    proof.hidden = true
    repair.hidden = true
    $('#show-code').onclick = $('#fix').onclick = null
  }
  function edited() {
    active?.abort()
    clearTimeout(timer)
    notice.textContent = ''
    delete notice.dataset.tone
    clear(trusted ? 'Edited' : 'Review shared code before checking.', trusted)
    button.disabled = false
    const current = editor
    queueMicrotask(() => { if (current === editor) current.diagnostics([]) })
    if (trusted) timer = setTimeout(check, 650)
  }
  function show(receipt, reveal) {
    details.hidden = false
    const standing = receipt.standing ?? receipt.status
    const source = editor.text()
    const { title, text, line, bound, counts, name, clause, inputs, trace, calls } = describe(receipt, source)
    if (bound) {
      if (reveal) editor.reveal(bound)
      repair.hidden = false
      $('#repair del').textContent = '− ' + bound.before
      $('#repair ins').textContent = '+ ' + bound.after
      $('#show-code').onclick = event => editor.reveal(bound, event)
      $('#fix').onclick = event => editor.reveal(bound, event, true)
    }
    status.textContent = title
    if (receipt.diagnostics.some(d => d.code === 'ACC0007' || d.code === 'ACC0008')) {
      status.textContent += ' · Review contract strength in Proof details.'
    }
    status.removeAttribute('aria-busy')
    function detail(tag, value) {
      const node = document.createElement(tag)
      node.textContent = value
      explanation.append(node)
    }
    if (counts && !bound) detail('small', counts)
    if (name) detail('strong', name)
    detail('div', text)
    if (inputs?.length) {
      const list = document.createElement('dl')
      for (const input of inputs) {
        const key = document.createElement('dt')
        const value = document.createElement('dd')
        key.textContent = input.name
        value.textContent = input.source ?? JSON.stringify(input.value)
        list.append(key, value)
      }
      explanation.append(list)
    }
    if (calls?.length) detail('code', calls.map(c => c.call + ' → ' + c.value).join('\n'))
    if (trace?.length) detail('code', trace.map(step => step.call).join(' → '))
    if (clause && !bound) detail('code', clause)
    if (line && line > 0 && line <= editor.text().split('\n').length) {
      const jump = document.createElement('button')
      jump.textContent = (bound ? 'View contract on line ' : 'Go to line ') + line
      jump.onclick = event => editor.jump(line, event)
      explanation.append(jump)
    }
    status.dataset.standing = standing
    if ('challenge' in picker.selectedOptions[0].dataset && standing === 'verified') {
      const kept = sources.get(selected).split('\n').map(l => l.trim()).filter(l => l.startsWith('ensures '))
        .every(clause => source.split('\n').some(l => l.trim() === clause))
      notice.textContent = kept ? 'Solved. Every check passes and the contract is unchanged.'
        : 'Every check passes, but the contract changed. Restore the original ensures lines.'
      notice.dataset.tone = kept ? 'solved' : 'warning'
    }
    output.textContent = JSON.stringify(receipt, null, 2)
    proof.hidden = false
    const rows = evidence(receipt)
    findings = rows
    editor.diagnostics(rows.filter(row => row.severity).map(row => ({
      ...row, message: [row.message, row.witness].filter(Boolean).join(' · '),
    })))
    for (const row of rows) {
      const item = document.createElement(row.line ? 'button' : 'div')
      if (row.line) item.onclick = event => editor.jump(row.line, event)
      const label = document.createElement('b')
      label.textContent = row.label
      if (row.code) label.title = row.code
      const line = document.createElement('small')
      line.textContent = row.line ? 'L' + row.line : ''
      const message = document.createElement('span')
      message.textContent = row.message
      item.append(label, line, message)
      if (row.witness) {
        const witness = document.createElement('mark')
        witness.textContent = row.witness
        item.append(witness)
      }
      if (row.severity) item.className = row.severity
      summary.append(item)
    }
  }
  async function check(reveal = false) {
    trusted = true
    button.classList.remove('primary')
    clearTimeout(timer)
    active?.abort()
    const controller = active = new AbortController()
    const source = editor.text()
    if (!source.trim()) return clear('Enter an Accord program to check.')
    button.disabled = true
    clear('Checking…', true)
    notice.textContent = ''
    delete notice.dataset.tone
    const started = performance.now()
    let standing, offer
    const current = () => active === controller && !controller.signal.aborted
    function strength(title, extend) {
      if (!current()) return
      standing = title
      status.textContent = title + '. Checking contract strength…'
      status.removeAttribute('aria-busy')
      details.hidden = false
      const stop = document.createElement('button')
      stop.textContent = 'Stop'
      stop.onclick = () => {
        if (!current()) return
        controller.abort()
        clear(title + '. Contract strength check stopped. No receipt.')
        button.disabled = false
        button.focus()
      }
      explanation.append(stop)
      offer = setTimeout(() => {
        if (!current()) return
        const more = document.createElement('button')
        more.textContent = 'Continue for up to 5 minutes total'
        more.onclick = () => {
          if (!current()) return
          extend()
          more.remove()
          stop.focus()
          status.textContent = title + '. Checking contract strength for up to 5 minutes total.'
        }
        explanation.append(more)
      }, Math.max(0, 5000 - (performance.now() - started)))
    }
    try {
      const receipt = await verify(source, controller.signal, strength)
      if (current()) {
        explanation.replaceChildren()
        show(receipt, reveal)
      }
    } catch (error) {
      if (current()) {
        if (standing && error.name !== 'DataError') {
          const reason = error.name === 'TimeoutError' ? 'timed out' : 'unavailable'
          clear(standing + '. Contract strength check ' + reason + '. No receipt.')
        } else clear('Check unavailable. ' + error.message)
        button.classList.add('primary')
      }
    } finally {
      clearTimeout(offer)
      if (active === controller) button.disabled = false
    }
  }
  button.onclick = () => check(true)
  $('#reset').onclick = () => { editor.replace(sources.get(selected)); if (trusted) check(true) }
  picker.onchange = () => {
    const key = picker.value
    const url = new URL('/playground', location.origin)
    if (key === 'shared') url.hash = sharedHash
    else url.searchParams.set('example', key)
    history.replaceState(null, '', url)
    openProgram(key)
  }
  $('#share').onclick = async () => {
    const source = editor.text()
    if (!source.trim() || new TextEncoder().encode(source).length > 16384) {
      notice.textContent = 'Enter a program up to 16 KiB.'
      return
    }
    const url = new URL('/playground', location.origin)
    url.hash = new URLSearchParams({ src: source })
    try {
      await navigator.clipboard.writeText(url.href)
      notice.textContent = 'Link copied. It includes your source, and opens without checking until the reader selects Check.'
    } catch {
      notice.textContent = 'Clipboard unavailable. Copy the link from the address bar.'
      history.replaceState(null, '', url)
    }
  }
  openProgram(selected)
  picker.disabled = false
}
start().catch(() => { $('#status').textContent = 'Could not open the editor. Reload to retry.' })
