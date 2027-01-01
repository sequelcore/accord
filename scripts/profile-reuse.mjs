// Diagnostic probe for docs/design/measurements/2026-12-31-stage-18.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join, resolve } from 'node:path'

const binary = resolve(process.argv[2])
if (process.argv[3]) assert.ok(['build', 'check'].includes(process.argv[3]))
const edits = [
  ['wc', 'wc', 'if name == "" {\n        Unknown', 'if "" == name {\n        Unknown'],
  ['e2-scorer', 'score', '\n    seconds > rat(0) and seconds <= rat(480)', '\n    rat(0) < seconds and seconds <= rat(480)'],
  ['e2-materials', 'text', 'let gap = if i == 0 { "" } else { sep }', 'let gap = if 0 == i { "" } else { sep }'],
]
const root = mkdtempSync(join(tmpdir(), 'accord-reuse-'))
const copy = (from, to) => cpSync(join('conformance', from), join(root, to), {
  recursive: true, filter: path => basename(path) !== '.accord',
})
const hash = data => createHash('sha256').update(data).digest('hex')

function run(name, command, condition, ledger) {
  const folder = join('programs', name)
  const out = join(root, name + '-' + condition)
  const args = command === 'check' ? ['check', folder, '--json']
    : ['build', folder, '--target', 'native', '--out', out]
  if (condition.startsWith('clean')) assert.ok(!existsSync(ledger))
  const start = performance.now()
  const result = spawnSync(binary, args, {
    cwd: root, maxBuffer: 64 * 1024 ** 2, timeout: 600_000,
    env: { ...process.env, ACCORD_PROFILE: '1', ACCORD_LEDGER_DIR: ledger, ACCORD_JOBS: '2' },
  })
  const ms = Math.round(performance.now() - start)
  if (result.error) throw result.error
  const trace = result.stderr.toString().trim()
  const check = command === 'check'
  assert.ok(result.status === 0 || (check && result.status === 3), trace + result.stdout.toString().slice(0, 400))
  const output = suffix => {
    const files = readdirSync(out).filter(file => file.endsWith(suffix))
    assert.equal(files.length, 1)
    return readFileSync(join(out, files[0]))
  }
  const receipt = command === 'check' ? result.stdout : output('.receipt.json')
  let reused = 0
  const comparable = JSON.parse(receipt, (key, value) => {
    if (key !== 'reused' || typeof value !== 'boolean') return value
    if (value) reused++
    return undefined
  })
  assert.equal(comparable.status, 'checked')
  const standing = comparable.standing
  if (check) assert.equal(result.status, ['incomplete', 'unverified'].includes(standing) ? 3 : 0)
  const evidence = { exit: result.status, standing, receipt: hash(JSON.stringify(comparable)), ir: check ? null : hash(output('.ll')) }
  console.log(JSON.stringify({ name, command, condition, ms, trace, reused, ...evidence }))
  return { evidence, reused }
}

try {
  for (const data of ['wc-data', 'e2-data']) copy('packages/' + data, 'packages/' + data)
  for (const [name, file, before, after] of edits) {
    copy('programs/' + name, 'programs/' + name)
    const path = join(root, 'programs', name, file + '.accord')
    const source = readFileSync(path, 'utf8').replaceAll('\r\n', '\n')
    assert.equal(source.split(before).length, 2, file)
    for (const command of ['build', 'check']) {
      if (process.argv[3] && command !== process.argv[3]) continue
      const ledger = join(root, 'ledger-' + name + '-' + command)
      writeFileSync(path, source)
      const clean = run(name, command, 'clean', ledger)
      assert.ok(readdirSync(ledger).length > 0)
      const warm = run(name, command, 'warm', ledger)
      assert.deepEqual(warm.evidence, clean.evidence)
      assert.ok(warm.reused > clean.reused)
      writeFileSync(path, source.replace(before, after))
      const edited = run(name, command, 'edit', ledger)
      assert.deepEqual(run(name, command, 'clean-edit', ledger + '-fresh').evidence, edited.evidence)
    }
  }
} finally {
  rmSync(root, { recursive: true, force: true })
}
