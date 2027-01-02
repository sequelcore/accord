// Times `accord run` on the wc port by phase. See README.md beside this file.
// Usage, from the repository root:
//   node measure.mjs <label>=<accord>[=<test binary>] ...
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const TEST = 'the_wc_port_gives_what_wc_gives'
const PROFILE = /accord profile(?: (\w+)=([\d.]+)ms|: example executions=(\d+))\r?\n/g
const VERIFY = ['normalize', 'obligations', 'decisions', 'examples', 'openness']
// What tests/run.rs removes, then what would change the command measured.
const REMOVED = ['LANG', 'LC_ALL', 'LC_CTYPE', 'POSIXLY_CORRECT', 'ACCORD_BACKEND', 'ACCORD_DEV_FAST',
  'ACCORD_DEV_DLL', 'ACCORD_LEDGER', 'ACCORD_LEDGER_DIR', 'ACCORD_EXAMPLE_CACHE', 'ACCORD_MANIFEST', 'ACCORD_PROFILE']
const clean = Object.fromEntries(Object.entries(process.env).filter(([name]) => !REMOVED.includes(name.toUpperCase())))
const node = process.env.ACCORD_NODE ?? process.execPath
const exe = process.platform === 'win32' ? '.exe' : ''

const builds = process.argv.slice(2).map(given => {
  const [label, accord, test] = given.split('=')
  assert.ok(label && accord, `not <label>=<accord>: ${given}`)
  return { label, accord: resolve(accord), test: test && resolve(test) }
})
assert.ok(builds.length > 0, 'name at least one build')
assert.equal(new Set(builds.map(build => build.label)).size, builds.length, 'labels differ')
for (const { accord, test } of builds) {
  // A test binary starts the accord it was compiled beside, not the one named here.
  if (test) assert.ok(readFileSync(test).includes(accord), `${test} doesn't run ${accord}`)
}

function spawn(program, args, options) {
  const start = performance.now()
  const result = spawnSync(program, args, { maxBuffer: 256 * 1024 ** 2, timeout: 1_800_000, ...options })
  const ms = performance.now() - start
  // A program may stop before it reads all its input.
  const early = ['EPIPE', 'EOF'].includes(result.error?.code) && result.status !== null
  if (result.error && !early) throw result.error
  return { ...result, ms }
}

const read = (folder, name) => existsSync(join(folder, name)) ? readFileSync(join(folder, name)) : Buffer.alloc(0)
function bytes(folder, name) {
  if (!existsSync(join(folder, name + '.bin'))) return read(folder, name)
  assert.ok(!existsSync(join(folder, name)), `${folder} holds both ${name} and ${name}.bin`)
  return read(folder, name + '.bin')
}
function lines(text) {
  const split = text.toString().split(/\r?\n/)
  if (split.at(-1) === '') split.pop()
  return split
}

const from = resolve('conformance')
const cases = readdirSync(join(from, 'wc')).sort().map(name => join(from, 'wc', name))
  .filter(folder => statSync(folder).isDirectory())
  .map(folder => {
    const env = lines(read(folder, 'env')).map(line => {
      const at = line.indexOf('=')
      assert.ok(at > 0, `${folder}: env holds NAME=value`)
      return [line.slice(0, at), line.slice(at + 1)]
    })
    const exit = readFileSync(join(folder, 'exit'), 'utf8').trim()
    assert.match(exit, /^\d+$/)
    return {
      folder,
      args: lines(read(folder, 'args')),
      env: { LC_ALL: 'C.UTF-8', ...Object.fromEntries(env) },
      stdin: bytes(folder, 'stdin'),
      want: { exit: Number(exit), stdout: bytes(folder, 'stdout'), stderr: read(folder, 'stderr').toString() },
    }
  })
assert.ok(cases.length > 1, 'no cases')

const root = mkdtempSync(join(tmpdir(), 'accord-run-phases-'))
let folders = 0

/** Runs one case in a fresh folder and requires its exact result. */
function runCase(program, args, given, env) {
  const cwd = join(root, `case-${folders++}`)
  mkdirSync(cwd)
  if (existsSync(join(given.folder, 'files'))) cpSync(join(given.folder, 'files'), cwd, { recursive: true })
  const result = spawn(program, [...args, ...given.args], { cwd, input: given.stdin, env: { ...clean, ...env, ...given.env } })
  const phases = {}
  // The program's own last line may not end, so a timing can follow it.
  const stderr = result.stderr.toString().replace(PROFILE, (_, phase, ms, executions) => {
    if (phase) phases[phase] = (phases[phase] ?? 0) + Number(ms)
    else phases.executions = Number(executions)
    return ''
  })
  const what = `${program} on ${given.folder}`
  assert.equal(result.status, given.want.exit, `${what}: exit code; stderr: ${stderr}`)
  assert.ok(result.stdout.equals(given.want.stdout), `${what}: stdout`)
  assert.equal(stderr, given.want.stderr, `${what}: stderr`)
  rmSync(cwd, { recursive: true, force: true })
  return { ms: result.ms, phases }
}

/** One row per run. A phase the build doesn't report is null, never zero. */
function split({ ms, phases }, launch) {
  const of = name => phases[name] ?? null
  const less = (total, parts) => parts.includes(null) || total === null ? null : total - parts.reduce((a, b) => a + b, 0)
  const row = { wall: ms, launch, ledger_open: of('ledger_open'), frontend: of('frontend'), verify: of('verify') }
  for (const name of VERIFY) row[name] = of(name)
  row.verify_rest = less(row.verify, VERIFY.map(of))
  row.execution = of('execution')
  row.outside = less(ms, [row.ledger_open, row.frontend, row.verify, row.execution])
  row.executions = of('executions')
  return row
}

const sum = values => values.reduce((a, b) => a + b, 0)
const quantile = (values, q) => values.toSorted((a, b) => a - b)[Math.floor(q * (values.length - 1))]
const round = value => value === null ? null : Math.round(value * 100) / 100
const print = value => console.log(JSON.stringify(value, (_, v) => typeof v === 'number' ? round(v) : v))

try {
  for (const build of builds) {
    const home = join(root, build.label)
    build.program = join(home, 'programs', 'wc')
    for (const folder of ['programs/wc', 'packages/wc-data/widths']) {
      mkdirSync(join(home, folder), { recursive: true })
      for (const file of readdirSync(join(from, folder))) {
        if (/\.(accord|toml)$/.test(file)) cpSync(join(from, folder, file), join(home, folder, file))
      }
    }
    const env = ledger => {
      mkdirSync(join(home, ledger))
      return { ACCORD_LEDGER_DIR: join(home, ledger), ACCORD_PROFILE: '1' }
    }
    print({
      label: build.label, accord: build.accord, bytes: statSync(build.accord).size,
      sha256: createHash('sha256').update(readFileSync(build.accord)).digest('hex'),
      cases: cases.length, jobs: process.env.ACCORD_JOBS ?? null, node: process.version,
    })
    // No evidence at all. The test never sees this: its builds come first.
    const cold = runCase(build.accord, ['run', build.program], cases[0], env('cold'))
    print({ label: build.label, run: 'cold', ...split(cold, null) })

    build.env = env('ledger')
    build.phases = {}
    const make = (phase, out, flags) => {
      const made = spawn(build.accord, ['build', build.program, ...flags, '--out', join(home, out)], { env: { ...clean, ...build.env } })
      assert.equal(made.status, 0, `${build.label} ${phase}: ${made.stderr}`)
      build.phases[phase] = made.ms
    }
    make('build_typescript', 'ts', [])
    build.module = join(home, 'ts', 'accord-main.ts')
    assert.ok(existsSync(build.module))
    writeFileSync(join(home, 'ts', 'package.json'), '{"type":"module"}\n')
    make('build_native', 'bin', ['--target', 'native'])
    build.native = join(home, 'bin', 'wc' + exe)
    assert.ok(existsSync(build.native))
    Object.assign(build, { rows: [], node: [], runs: [] })
  }

  cases.forEach((given, at) => {
    // The builds take turns going first, so drift doesn't favor one of them.
    for (let turn = 0; turn < builds.length; turn++) {
      const build = builds[(at + turn) % builds.length]
      // Starting the process without a command: usage, and exit 2.
      const launch = spawn(build.accord, [], { env: clean })
      assert.equal(launch.status, 2)
      const row = split(runCase(build.accord, ['run', build.program], given, build.env), launch.ms)
      print({ label: build.label, run: at, case: given.folder.slice(from.length + 1), ...row })
      build.rows.push(row)
      build.node.push(runCase(node, ['--experimental-strip-types', '--disable-warning=ExperimentalWarning', build.module], given, {}).ms)
      build.runs.push(runCase(build.native, [], given, {}).ms)
    }
  })

  for (const build of builds) {
    const warm = build.rows.slice(1)
    const over = pick => Object.fromEntries(Object.keys(warm[0]).map(name => {
      const values = warm.map(row => row[name])
      return [name, values.includes(null) ? null : pick(values)]
    }))
    const phases = {
      ...build.phases, first_run: build.rows[0].wall, other_runs: sum(warm.map(row => row.wall)),
      node: sum(build.node), native: sum(build.runs),
    }
    if (build.test) {
      const ledger = join(root, build.label, 'test-ledger')
      mkdirSync(ledger)
      const test = spawn(build.test, [TEST, '--exact', '--nocapture'], {
        cwd: resolve('crates/accord'), env: { ...clean, ACCORD_LEDGER_DIR: ledger, RUST_MIN_STACK: '67108864' },
      })
      const said = String(test.stdout) + test.stderr
      assert.equal(test.status, 0, said)
      assert.match(said, /test result: ok\. 1 passed/)
      assert.doesNotMatch(said, /not built natively/)
      phases.actual_test = test.ms
    }
    print({ label: build.label, summary: 'test phases, ms', ...phases })
    print({ label: build.label, summary: `median of ${warm.length} warm runs, ms`, ...over(values => quantile(values, 0.5)) })
    print({ label: build.label, summary: `90th percentile of ${warm.length} warm runs, ms`, ...over(values => quantile(values, 0.9)) })
  }
} finally {
  rmSync(root, { recursive: true, force: true })
}
