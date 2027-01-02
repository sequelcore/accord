import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const [, , binary, jobs, runs] = process.argv
if (!binary || !['2', '4', '8'].includes(jobs) || !/^(?:[1-9]|1[0-9]|20)$/.test(runs)) {
  throw new Error('Usage: node repeat.mjs ACCORD JOBS(2|4|8) RUNS(1..20)')
}
const accord = resolve(binary)
const source = resolve('conformance/cases/build-sum.accord')
const hash = file => createHash('sha256').update(readFileSync(file)).digest('hex')
const identity = { accord: hash(accord), source: hash(source), jobs: Number(jobs) }
const expected = [
  ['proved', null], ['proved', null],
  ['undecided', 'cvc5: the solver reached its resource limit'],
  ['passed', null], ['passed', null],
]
for (let run = 1; run <= Number(runs); run++) {
  const start = performance.now()
  const result = spawnSync(accord, ['check', source, '--json', '--cross-check', '--jobs', jobs], {
    encoding: 'utf8',
    env: { ...process.env, ACCORD_JOBS: jobs, ACCORD_LEDGER: '0',
      ACCORD_MANIFEST: '0', ACCORD_EXAMPLE_CACHE: '0' },
  })
  const seconds = (performance.now() - start) / 1000
  if (result.error) throw result.error
  if (result.stderr) process.stderr.write(result.stderr)
  const receipt = JSON.parse(result.stdout)
  if (receipt.status !== 'checked') throw new Error(result.stdout)
  const outcomes = [
    ...receipt.definitions.flatMap(d => d.obligations.map(o => [o.outcome, o.reason ?? null])),
    ...receipt.definitions.flatMap(d => d.examples.map(e => [e.run, null])),
  ]
  console.log(JSON.stringify({ ...identity, run, seconds, exit: result.status, outcomes }))
  if (result.status !== 3 || JSON.stringify(outcomes) !== JSON.stringify(expected)) {
    process.exitCode = 1
  }
}
