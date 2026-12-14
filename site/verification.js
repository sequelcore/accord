export async function verify(source, signal) {
  const response = await fetch('/check', {
    method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: source, signal,
  })
  if (!response.ok) throw new Error(await response.text())
  return response.json()
}

const labels = { verified: 'Verified', failed: 'Check failed', incomplete: 'Incomplete',
  unverified: 'Unverified', rejected: 'Does not compile', unavailable: 'Check unavailable' }

export function describe(receipt) {
  const standing = receipt.standing ?? receipt.status
  const title = labels[standing] ?? 'Check unavailable'
  const obligations = receipt.definitions.flatMap(def => def.obligations ?? [])
  const examples = receipt.definitions.flatMap(def => def.examples ?? [])
  const failure = obligations.find(item => item.outcome === 'refuted')
  const failedExample = examples.find(item => item.run === 'failed')
  const diagnostic = receipt.diagnostics[0]
  if (failure) {
    const inputs = Array.isArray(failure.counterexample) ? failure.counterexample
      .map(item => item.name + ' = ' + (item.source ?? JSON.stringify(item.value))).join(', ') : ''
    return {
      title: failure.kind === 'overflow' ? 'Overflow on line ' + failure.line : title,
      text: [inputs, 'Refuted claim: ' + failure.clause.replaceAll('`', '')].filter(Boolean).join('\n'),
      line: failure.line,
    }
  }
  if (failedExample) return { title, text: failedExample.reason ?? failedExample.text, line: failedExample.line }
  if (standing === 'verified') {
    const proved = obligations.filter(item => item.outcome === 'proved').length
    const passed = examples.filter(item => item.run === 'passed').length
    const counts = []
    if (proved) counts.push(proved + (proved === 1 ? ' obligation proved' : ' obligations proved'))
    if (passed) counts.push(passed + (passed === 1 ? ' example passed' : ' examples passed'))
    return { title, text: counts.join(' · ') }
  }
  return { title, text: diagnostic?.message ?? diagnostic?.action?.replaceAll('_', ' ') ?? 'Review the proof details.', line: diagnostic?.line }
}

export function retryResult(receipt) {
  const obligations = receipt.definitions.flatMap(def => def.obligations ?? [])
  const examples = receipt.definitions.flatMap(def => def.examples ?? [])
  const refuted = obligations.filter(item => item.outcome === 'refuted')
  const witness = refuted[0]?.counterexample?.find(input => input.name === 'status')
  if (!examples.length || examples.some(item => item.run !== 'passed') ||
      !(receipt.standing === 'verified' || (receipt.standing === 'failed' && witness))) {
    return describe(receipt)
  }
  const result = refuted.length ? `${refuted.length} contract refuted` : `${obligations.length} obligations proved`
  return {
    title: `${examples.length} examples passed\n${result}`,
    text: witness ? 'status = ' + witness.source : '',
  }
}
