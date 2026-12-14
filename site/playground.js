import { verify, describe, retryResult } from './verification.js'
import { createEditor } from './editor.js'

const $ = selector => document.querySelector(selector)
function evidence(receipt) {
  const rows = []
  for (const definition of receipt.definitions) {
    for (const item of definition.obligations ?? []) {
      const witness = Array.isArray(item.counterexample) ? item.counterexample
        .map(input => input.name + ' = ' + (input.source ?? JSON.stringify(input.value))).join(', ') : ''
      rows.push({ line: item.line, label: item.outcome, message: item.clause, witness,
        severity: item.outcome === 'proved' ? null : 'error' })
    }
    for (const item of definition.examples ?? []) {
      rows.push({ line: item.line, label: item.run, message: item.text, witness: item.reason,
        severity: item.run === 'passed' ? null : 'error' })
    }
  }
  for (const d of receipt.diagnostics) {
    if (rows.some(row => row.severity && row.line === d.line) && !d.message) continue
    rows.push({ line: d.line, label: d.code, message: d.message ?? d.action.replaceAll('_', ' '),
      severity: d.severity === 'error' ? 'error' : 'warning' })
  }
  return rows.sort((a, b) => Number(!!b.severity) - Number(!!a.severity))
}

async function start() {
  window.addEventListener('hashchange', () => location.reload())
  const status = $('#status')
  const summary = $('#summary')
  const output = $('#output')
  const notice = $('#notice')
  const button = $('#check')
  const shared = new URLSearchParams(location.hash.slice(1)).get('src')
  const id = new URLSearchParams(location.search).get('example') ?? '0'
  const examples = await (await fetch('/examples.json')).json()
  const initial = shared ?? (/^\d+$/.test(id) && examples[id])
  if (!initial || new TextEncoder().encode(initial).length > 16384) {
    status.textContent = 'Invalid program. Open an example from the reference.'
    return
  }
  const editor = createEditor($('#source'), initial, edited)
  const retry = $('#retry')
  const fault = examples[new URL(retry.href).searchParams.get('example')]
  const fixed = examples[retry.dataset.fixed]
  const demo = shared === null && (initial === fault || initial === fixed)
  if (demo) retry.replaceWith('The original axios-retry policy retries server errors from 500 through 599.')
  else retry.hidden = shared !== null
  const fix = $('#fix')
  fix.onclick = () => editor.replace(fixed)
  const explanation = $('#explanation')
  const proof = $('#proof')
  let timer, active
  let trusted = shared === null
  function clear(message) {
    status.removeAttribute('aria-busy')
    status.textContent = message
    delete status.dataset.standing
    output.textContent = ''
    summary.replaceChildren()
    explanation.replaceChildren()
    proof.hidden = true
    fix.hidden = true
  }
  function edited() {
    retry.hidden = true
    active?.abort()
    clearTimeout(timer)
    notice.textContent = ''
    clear(trusted ? 'Edited' : 'Review shared code before checking.')
    button.disabled = false
    queueMicrotask(() => editor.diagnostics([]))
    if (trusted) timer = setTimeout(check, 650)
  }
  function show(receipt) {
    status.removeAttribute('aria-busy')
    const standing = receipt.standing ?? receipt.status
    const source = editor.text()
    const { title, text, line } = demo && (source === fault || source === fixed)
      ? retryResult(receipt) : describe(receipt)
    fix.hidden = !(demo && source === fault && standing === 'failed')
    status.textContent = title
    explanation.textContent = text
    if (line && line > 0 && line <= editor.text().split('\n').length) {
      const jump = document.createElement('button')
      jump.textContent = 'Go to line ' + line
      jump.onclick = () => editor.jump(line)
      explanation.append(jump)
    }
    status.dataset.standing = standing
    output.textContent = JSON.stringify(receipt, null, 2)
    proof.hidden = false
    const rows = evidence(receipt)
    editor.diagnostics(rows.filter(row => row.severity).map(row => ({
      ...row, message: [row.message, row.witness].filter(Boolean).join(' · '),
    })))
    for (const row of rows) {
      const item = document.createElement(row.line ? 'button' : 'div')
      if (row.line) item.onclick = () => editor.jump(row.line)
      const label = document.createElement('b')
      label.textContent = row.label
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
  async function check() {
    trusted = true
    clearTimeout(timer)
    active?.abort()
    const controller = active = new AbortController()
    const source = editor.text()
    if (!source.trim()) return clear('Enter an Accord program to check.')
    button.disabled = true
    clear('Checking…')
    status.setAttribute('aria-busy', 'true')
    try {
      const receipt = await verify(source, controller.signal)
      if (!controller.signal.aborted) show(receipt)
    } catch (error) {
      if (!controller.signal.aborted) clear('Check unavailable. ' + error.message)
    } finally {
      if (active === controller) button.disabled = false
    }
  }
  button.onclick = check
  $('#reset').onclick = () => { editor.replace(initial); if (trusted) check() }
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
      notice.textContent = 'Link copied. It includes your source and requires a local Accord site.'
    } catch {
      notice.textContent = 'Clipboard unavailable. Copy the link from the address bar.'
      history.replaceState(null, '', url)
    }
  }
  if (trusted) check()
  else clear('Review shared code before checking.')
}
start().catch(() => { $('#status').textContent = 'Could not open the editor. Reload to retry.' })
