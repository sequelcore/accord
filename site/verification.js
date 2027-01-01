export async function verify(source, signal, onStrength, onReady) {
  if (document.querySelector('[data-checker="browser"]')) {
    // Continue removes only the first deadline. The total includes time
    // already spent on proofs, and each solver retains its own limits.
    const budget = new AbortController()
    const deadline = AbortSignal.any([signal, budget.signal])
    const expire = () => budget.abort(new DOMException('Check timed out.', 'TimeoutError'))
    let timer, limit
    const loading = setTimeout(() => {
      budget.abort(new DOMException('Loading the checker and solvers timed out.', 'TimeoutError'))
    }, 60000)
    function ready() {
      clearTimeout(loading)
      timer = setTimeout(expire, 60000)
      limit = setTimeout(expire, 300000)
      onReady?.()
    }
    try {
      const { check } = await import('./wasm/verify.js')
      return await check(source, deadline, standing => onStrength?.(labels[standing], () => clearTimeout(timer)), ready)
    } finally {
      clearTimeout(loading)
      clearTimeout(timer)
      clearTimeout(limit)
    }
  }
  const response = await fetch('/check', {
    method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: source, signal,
  })
  if (!response.ok) throw new Error(await response.text())
  return response.json()
}

const labels = { verified: 'Verified', no_postcondition: 'Checked without a postcondition', failed: 'Check failed', incomplete: 'Incomplete',
  unverified: 'Unverified', rejected: 'Does not compile', unavailable: 'Check unavailable' }

const failures = {
  postcondition: 'The result breaks this contract.',
  overflow: 'An operation can exceed the limit of its type.',
  bounds: 'An index can fall outside the list.',
  coverage: 'No decision row matches this input.',
  row_reachability: 'No allowed input can reach this decision row.',
  precondition: 'A call can violate the condition its caller must meet.',
  termination: 'A recursive call can break the rule for making progress.',
  stack_depth: 'A recursive call can exceed the stack limit.',
  invariant: 'The state can break an invariant.',
  allowed: 'Accord ruled out an allowed input for this step.',
}

// A short label and a sentence for each diagnostic code in docs/receipt-json.md.
const diagnostics = {
  ACC0001: ['rejected', 'The source does not compile.'],
  ACC0003: ['undecided', 'The solvers could not settle this obligation.'],
  ACC0004: ['unsupported', 'The checker cannot handle this obligation yet.'],
  ACC0006: ['open case', 'The contract allows more than one result for some input.'],
  ACC0007: ['weak', 'A changed body still satisfies this contract. It may say too little.'],
  ACC0008: ['untested', 'Accord could not test how much this contract rules out.'],
  ACC0009: ['unavailable', 'A required solver is unavailable.'],
  ACC0010: ['undecided', 'The search for inputs with two allowed results did not finish.'],
  ACC0012: ['unchecked', 'Nothing checks this function yet. Add a contract or an example.'],
  ACC0013: ['not proved', 'A called function’s contract allows results its body never returns.'],
  ACC0014: ['not proved', 'It calls a function that is not verified.'],
  ACC0015: ['unreached', 'It fails only from a state no run was found to reach.'],
  ACC0019: ['empty domain', 'No input satisfies all the requirements. The proof covers no calls.'],
  ACC0020: ['unreachable condition', 'No allowed input satisfies the left side of this implication.'],
  ACC0016: ['not proved', 'A step has a parameter the explorer cannot try.'],
}

function pointer(receipt, path) {
  return path?.split('/').slice(1).reduce((node, key) => node?.[key], receipt)
}

// Plain words for a receipt diagnostic. The code stays available as a title.
export function diagnosticText(d, receipt) {
  const [label, sentence] = diagnostics[d.code] ?? [d.code, d.action?.replaceAll('_', ' ')]
  if (d.message) return { label, message: d.message }
  const callees = d.code === 'ACC0014' ? pointer(receipt, d.evidence) : null
  const names = Array.isArray(callees) ? callees.map(c => c?.name ?? c).filter(n => typeof n === 'string') : []
  return { label, message: names.length
    ? 'It calls ' + names.join(', ') + ', which ' + (names.length === 1 ? 'is' : 'are') + ' not verified.'
    : sentence }
}

function count(n, noun, action) {
  return n + ' ' + noun + (n === 1 ? '' : 's') + ' ' + action
}

export function describe(receipt, source = '') {
  const standing = receipt.standing ?? receipt.status
  const title = labels[standing] ?? 'Check unavailable'
  const obligations = receipt.definitions.flatMap(def => def.obligations ?? [])
  const examples = receipt.definitions.flatMap(def => def.examples ?? [])
  const passed = examples.filter(item => item.run === 'passed').length
  const proved = obligations.filter(item => item.outcome === 'proved').length
  const refuted = obligations.filter(item => item.outcome === 'refuted')
  const failed = examples.filter(item => item.run === 'failed')
  const open = obligations.length - proved - refuted.length
  const counts = [
    passed && count(passed, 'example', 'passed'),
    failed.length && count(failed.length, 'example', 'failed'),
    proved && count(proved, 'obligation', 'proved'),
    refuted.length && count(refuted.length, 'obligation', 'refuted'),
    open && count(open, 'obligation', 'unresolved'),
  ].filter(Boolean).join(' · ')
  const diagnostic = receipt.diagnostics.find(d => d.severity === 'error') ?? receipt.diagnostics[0]
  const item = refuted[0] ?? obligations.find(o => o.outcome !== 'proved')
  if (!refuted.length && failed.length) {
    const example = failed[0]
    return { title, counts, text: example.reason ?? example.text, line: example.line }
  }
  if (!item) {
    if (standing === 'verified' || standing === 'no_postcondition') return { title, text: counts }
    const def = receipt.definitions.find(d => d.hash === diagnostic?.definition)
    const gap = def?.openness?.open
    if (diagnostic?.code === 'ACC0006' && gap) {
      const [a, b] = gap.results
      return { title, counts, line: def.line, name: def.name, inputs: gap.inputs,
        text: 'The contract allows both ' + a.source + ' and ' + b.source +
          ' for the same input. The function returns ' + gap.implementation.source + '.' }
    }
    const reasons = {
      ACC0010: def?.openness?.undecided,
      ACC0012: 'There is no checked evidence yet. Add a contract or an example.',
    }
    return { title, counts, text: diagnostic?.message ?? reasons[diagnostic?.code] ?? (diagnostic && diagnosticText(diagnostic, receipt).message) ??
      'Review the proof details to see what remains unchecked.', line: diagnostic?.line }
  }
  const def = receipt.definitions.find(d => d.obligations?.includes(item))
  const inputs = Array.isArray(item.counterexample) ? item.counterexample : []
  const result = { title, counts, line: item.line, name: def.name, clause: item.clause, inputs,
    trace: item.trace, calls: item.calls }
  if (item.outcome !== 'refuted') {
    const reasons = {
      not_inductive: 'This step can break the rule from a state Accord has not shown to be reachable.',
      weak_callee: 'A called function’s contract allows a result that its implementation does not return.',
      unsupported: 'The checker cannot handle this obligation.',
      undecided: 'The solver could not settle this obligation.',
    }
    result.text = item.reason ?? reasons[item.outcome] ?? 'This obligation remains unresolved.'
    return result
  }
  result.text = failures[item.kind] ?? 'Accord refuted this obligation.'
  if (item.kind === 'overflow') result.title = 'Overflow on line ' + item.line
  if (standing === 'failed' && refuted.length === 1 && !open && passed === examples.length &&
      item.kind === 'postcondition') {
    result.title = (passed ? count(passed, 'example', 'passed') + '\n' : '') + '1 contract failed'
    result.bound = suggestBound(source, def, item, inputs)
    if (result.bound) {
      const { name, op, old, replacement } = result.bound
      const comparison = { '<': 'below', '<=': 'at most', '>': 'above', '>=': 'at least' }[op]
      result.text = 'The function checks whether ' + name + ' is ' + comparison + ' ' + old +
        '. The contract uses ' + replacement + ' as the limit.'
    }
  }
  return result
}

// A suggestion, never proof. Only handle a single-expression Boolean body
// mirroring a failed implication except for one integer comparison.
function suggestBound(source, def, item, inputs) {
  const lines = source.split('\n')
  if (!lines[def.line - 1]?.trim().startsWith('pub fn ' + def.name + '(') &&
      !lines[def.line - 1]?.trim().startsWith('fn ' + def.name + '(')) return
  if (lines[item.line - 1]?.trim() !== item.clause || item.line <= def.line) return
  const expected = item.clause.match(/^ensures result implies (.+)$/)?.[1] ??
    item.clause.match(/^ensures (.+) implies result$/)?.[1]
  if (!expected) return
  let brace = item.line
  while (lines[brace]?.trim().startsWith('ensures ')) brace++
  const others = lines.slice(def.line, brace).map(l => l.trim())
    .filter(l => l.startsWith('ensures ') && l !== item.clause)
    .filter(l => (l.match(/^ensures result implies (.+)$/)?.[1] ??
      l.match(/^ensures (.+) implies result$/)?.[1]) !== expected)
  if (lines[brace]?.trim() !== '{' || lines[brace + 2]?.trim() !== '}') return
  const line = lines[brace + 1]
  const body = line.trim()
  if (body.includes('//') || body.includes('\\')) return
  // Skip quoted strings. Require the same expression on both sides of
  // the changed literal, including every other comparison.
  for (const m of body.matchAll(/"[^"]*"|\b([a-zA-Z_]\w*)\s*(<=|>=|<|>)\s*(\d+)\b/g)) {
    const [, name, op, old] = m
    if (!name) continue
    // Changing the literal must not break another guarantee about this
    // input, and the comparison must be on the input itself.
    if (others.some(l => new RegExp('\\b' + name + '\\b').test(l))) continue
    const end = m.index + m[0].length
    if (/[-+*/%]$/.test(body.slice(0, m.index).trimEnd()) ||
        /^[-+*/%]/.test(body.slice(end).trimStart())) continue
    const value = inputs.find(input => input.name === name && input.type?.kind === 'integer')?.source
    if (!value || !/^-?\d+$/.test(value)) continue
    const start = m.index + m[0].length - old.length
    const replacement = expected.slice(start).match(/^\d+\b/)?.[0]
    if (!replacement || body.slice(0, start) + replacement + body.slice(start + old.length) !== expected) continue
    const x = BigInt(value)
    const matches = n => ({ '<': x < n, '<=': x <= n, '>': x > n, '>=': x >= n })[op]
    if (matches(BigInt(old)) === matches(BigInt(replacement))) continue
    return { line: brace + 2, column: line.indexOf(body) + start, name, op, old, replacement,
      before: m[0], after: m[0].slice(0, -old.length) + replacement }
  }
}
