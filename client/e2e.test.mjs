// Drives the whole application: the page in a real browser, its gateway, and
// conformance/programs/file-counter-service with its database, served by the
// interpreter, Node and native code.
// Usage: node --test client/e2e.test.mjs
// Set ACCORD_BROWSER to choose the browser and ACCORD_BIN the `accord` to test.
// The builds read ACCORD_Z3, ACCORD_CVC5 and ACCORD_CLANG.
//
// Every fault comes from outside the application, and no test sleeps: each
// waits for the page, for an answer or for a process to exit.
// crates/accord/tests/integrated.rs covers the same service without a browser.
import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { once } from 'node:events'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { request } from 'node:http'
import { createRequire } from 'node:module'
import { connect, createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { DatabaseSync } from 'node:sqlite'
import { after, before, test } from 'node:test'
import { promisify } from 'node:util'
import { buildStateModule } from './build.mjs'
import { startGateway } from './server.mjs'

const TIMEOUT = 120_000
const WAIT = 30_000
const EXE = process.platform === 'win32' ? '.exe' : ''
const root = resolve(import.meta.dirname, '..')
const program = join(root, 'conformance/programs/file-counter-service')

/** The pinned Playwright, from whichever package has it installed. */
function playwright() {
  for (const folder of ['../site/wasm/', '../site/']) {
    try {
      return createRequire(new URL(folder, import.meta.url))('playwright-core')
    } catch (error) {
      if (error.code !== 'MODULE_NOT_FOUND') throw error
    }
  }
  throw new Error('playwright-core is not installed: run `npm ci --prefix site/wasm`')
}

/** The browser to launch: ACCORD_BROWSER, else an installed Edge or Chrome.
 * With `undefined`, Playwright launches the Chromium in its own cache. */
function browserPath() {
  if (process.env.ACCORD_BROWSER) return process.env.ACCORD_BROWSER
  const { env } = process
  const installed = {
    win32: [env['ProgramFiles(x86)'], env.ProgramFiles, env.LOCALAPPDATA].filter(Boolean).flatMap(folder => [
      join(folder, 'Microsoft/Edge/Application/msedge.exe'),
      join(folder, 'Google/Chrome/Application/chrome.exe'),
    ]),
    darwin: [
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    ],
    linux: ['/usr/bin/microsoft-edge', '/usr/bin/google-chrome', '/usr/bin/chromium'],
  }
  return installed[process.platform]?.find(path => existsSync(path))
}

/** The same `accord` that `buildStateModule` finds. */
function accordPath() {
  if (process.env.ACCORD_BIN) return process.env.ACCORD_BIN
  const built = ['debug', 'release'].map(profile => join(root, 'target', profile, `accord${EXE}`))
  return built.find(file => existsSync(file)) ?? `accord${EXE}`
}

const EXECUTORS = ['interpreter', 'Node', 'native']
/** The command that serves the program with each executor. */
const commands = {}
let folder, stateJsPath, browser

before(async () => {
  folder = await mkdtemp(join(tmpdir(), 'accord-e2e-'))
  const accord = accordPath()
  const build = (...flags) => promisify(execFile)(accord, ['build', program, ...flags], { maxBuffer: 2 ** 26 })
  stateJsPath = await buildStateModule(join(folder, 'state.mjs'), accord)

  // It proves the program, and the other executors reuse its ledger.
  const modules = join(folder, 'ts')
  await build('--out', modules)
  await writeFile(join(modules, 'package.json'), '{"type":"module"}\n')
  commands.interpreter = [accord, 'serve', program]
  commands.Node = [process.execPath, '--disable-warning=ExperimentalWarning', join(modules, 'serve.ts')]
  const native = join(folder, 'native')
  try {
    await build('--target', 'native', '--out', native, '--entry', 'handle')
    commands.native = [join(native, `file-counter-service${EXE}`)]
  } catch (error) {
    // Only a clang out of range or missing leaves native code out, never in CI.
    if (process.env.CI || !error.stderr?.includes('[ACC0017]')) throw error
  }
  browser = await playwright().chromium.launch({ executablePath: browserPath() })
}, { timeout: 900_000 })

after(async () => {
  await browser?.close()
  if (folder) await rm(folder, { recursive: true, force: true })
})

/** Runs `run` with each executor, as a test of its own. */
function withEachExecutor(name, run) {
  for (const executor of EXECUTORS) {
    test(`${executor}: ${name}`, { timeout: TIMEOUT }, async t => {
      if (!commands[executor]) return t.skip('no clang in the supported range')
      const own = join(folder, `${executor}-${name.replace(/\W+/g, '-')}`)
      await mkdir(own)
      await run(t, executor, join(own, 'jobs.db'))
    })
  }
}

/** A running service, which `stop` tells to shut down by ending its input. */
async function startService(t, executor, dbPath, flags = []) {
  const [file, ...args] = commands[executor]
  const child = spawn(file, [...args, '--db', dbPath, '--shutdown-on-stdin-eof', '--shutdown-grace', '100000', ...flags])
  t.after(() => child.kill())
  let stderr = ''
  child.stderr.setEncoding('utf8').on('data', said => { stderr += said })
  const closed = once(child, 'close')
  const line = await Promise.race([
    once(createInterface({ input: child.stdout }), 'line').then(([said]) => said),
    closed.then(([code]) => { throw new Error(`${executor} exited with ${code}: ${stderr}`) }),
  ])
  const port = Number(/^listening on 127\.0\.0\.1:(\d+)$/.exec(line)?.[1])
  assert.ok(port, `${executor} said ${line}`)
  return {
    port,
    stop: () => child.stdin.end(),
    /** Waits for the exit, which must be clean and leave only the database. */
    async exited() {
      const [code] = await closed
      assert.deepEqual({ code, stderr }, { code: 0, stderr: '' }, `${executor} exits`)
      for (const suffix of ['-wal', '-shm']) assert.equal(existsSync(dbPath + suffix), false, `${suffix} is left behind`)
      assert.deepEqual(sql(dbPath, 'PRAGMA integrity_check'), [{ integrity_check: 'ok' }])
    },
  }
}

/** Runs `statement` on a connection of its own, as another program would. */
function sql(dbPath, statement) {
  const db = new DatabaseSync(dbPath, { timeout: 5000 })
  try {
    return db.prepare(statement).all().map(row => ({ ...row }))
  } finally {
    db.close()
  }
}

const savedJobs = dbPath => sql(dbPath, 'SELECT * FROM jobs ORDER BY id')

const FILE = { name: 'notes – 1.txt', mimeType: 'text/plain', buffer: Buffer.from('one two\nthree\ncaf\u00e9') }
const COUNTS = { filename: FILE.name, lines: 2, words: 4, bytes: 19, chars: 18, max_line: 7 }
const rowName = id => `Job #${id}, ${FILE.name}, 2 lines, 4 words, 19 bytes`

/** Opens the page on a gateway of its own, and records the key of every job
 * the page submits. */
async function openPage(t, servicePort, dbPath) {
  const gateway = await startGateway({ stateJsPath, servicePort, dbPath })
  t.after(() => gateway.close())
  const context = await browser.newContext()
  t.after(() => context.close())
  const page = await context.newPage()
  page.setDefaultTimeout(WAIT)
  const keys = []
  page.on('request', sent => {
    if (sent.method() === 'POST') keys.push(sent.headers()['x-accord-job-key'])
  })
  await page.goto(gateway.url)
  const button = page.getByRole('button', { name: 'Submit job', exact: true })
  return {
    page,
    gateway,
    keys,
    choose: () => page.getByLabel('Choose input file').setInputFiles(FILE),
    submit: () => button.click(),
    /** Waits for the phase of the submission that the page's machine is in. */
    phase: phase => page.waitForFunction(wanted => window.__accordUiState?.().submission.phase === wanted, phase),
    alert: text => page.getByRole('alert').filter({ hasText: text }).waitFor(),
    row: id => page.getByRole('button', { name: rowName(id), exact: true }),
    /** How many saved results the page lists. */
    listed: () => page.locator('#history-list button').count(),
  }
}

/** The one job saved, which must hold `FILE`'s counts. */
function onlyJob(dbPath) {
  const jobs = savedJobs(dbPath)
  assert.equal(jobs.length, 1, JSON.stringify(jobs))
  const [{ id, job_key: key, ...counts }] = jobs
  assert.deepEqual(counts, COUNTS)
  return { id, key }
}

withEachExecutor('a saved result outlives the service and the page', async (t, executor, dbPath) => {
  const service = await startService(t, executor, dbPath)
  const ui = await openPage(t, service.port, dbPath)
  await ui.choose()
  await ui.submit()
  await ui.phase('succeeded')
  const { id, key } = onlyJob(dbPath)
  assert.deepEqual(ui.keys, [key])
  await ui.row(id).waitFor()
  service.stop()
  await service.exited()

  const again = await startService(t, executor, dbPath, ['--port', String(service.port)])
  assert.equal(again.port, service.port)
  await ui.page.reload()
  await ui.row(id).waitFor()
  await ui.row(id).click()
  const details = await ui.page.locator('#details-body dd').allTextContents()
  assert.deepEqual(details, [`#${id}`, FILE.name, '2', '4', '18', '19'])

  // The service that started again takes new jobs, under new keys.
  await ui.choose()
  await ui.submit()
  await ui.phase('succeeded')
  assert.equal(savedJobs(dbPath).length, 2)
  assert.equal(await ui.listed(), 2)
  again.stop()
  await again.exited()
})

withEachExecutor('an answer lost after the commit is retried without a second row', async (t, executor, dbPath) => {
  const service = await startService(t, executor, dbPath)
  const ui = await openPage(t, service.port, dbPath)
  await ui.choose()
  const { promise: answered, resolve: hear } = Promise.withResolvers()
  await ui.page.route('**/api/jobs', async route => {
    const sent = route.request()
    if (sent.method() !== 'POST') return route.fallback()
    // Playwright sends this copy itself. It adds what only a browser would,
    // and doesn't see the bytes of a file the page sends.
    const answer = await route.fetch({
      headers: { ...sent.headers(), 'origin': ui.gateway.url, 'sec-fetch-site': 'same-origin' },
      postData: FILE.buffer,
    })
    hear({ status: answer.status(), body: await answer.text() })
    await route.abort('connectionreset')
  })
  await ui.submit()
  const lost = await answered
  assert.equal(lost.status, 200, lost.body)
  await ui.alert('Count failed')
  await ui.phase('failed')
  const saved = onlyJob(dbPath)
  assert.equal(JSON.parse(lost.body).id, saved.id)

  await ui.page.unroute('**/api/jobs')
  await ui.submit()
  await ui.phase('succeeded')
  assert.deepEqual(ui.keys, [saved.key, saved.key], 'the retry names the same job')
  assert.deepEqual(onlyJob(dbPath), saved)
  await ui.row(saved.id).waitFor()
  assert.equal(await ui.listed(), 1)
  service.stop()
  await service.exited()
})

withEachExecutor('a failed transaction is announced and saves nothing', async (t, executor, dbPath) => {
  const service = await startService(t, executor, dbPath)
  const ui = await openPage(t, service.port, dbPath)
  await ui.choose()
  await ui.submit()
  await ui.phase('succeeded')
  const first = onlyJob(dbPath)

  sql(dbPath, "CREATE TRIGGER fail_insert BEFORE INSERT ON jobs BEGIN SELECT RAISE(ABORT, 'injected'); END")
  await ui.submit()
  await ui.alert('Count failed — Constraint failed')
  await ui.phase('failed')
  assert.deepEqual(onlyJob(dbPath), first)
  assert.deepEqual(sql(dbPath, 'PRAGMA integrity_check'), [{ integrity_check: 'ok' }])

  sql(dbPath, 'DROP TRIGGER fail_insert')
  await ui.submit()
  await ui.phase('succeeded')
  assert.equal(await ui.page.getByRole('alert').textContent(), '')
  assert.equal(savedJobs(dbPath).length, 2)
  assert.equal(await ui.listed(), 2)
  service.stop()
  await service.exited()
})

/** Passes connections on to `servicePort`, holding back the last byte of the
 * first request until `release` is called. */
async function holdingTheLastByte(t, servicePort) {
  const { promise: held, resolve: holding } = Promise.withResolvers()
  const { promise: released, resolve: release } = Promise.withResolvers()
  const sockets = []
  const proxy = createServer(async client => {
    const service = connect(servicePort, '127.0.0.1')
    sockets.push(client, service)
    for (const socket of [client, service]) socket.on('error', () => {})
    service.pipe(client)
    let request = Buffer.alloc(0)
    for await (const chunk of client.iterator({ destroyOnReturn: false })) {
      request = Buffer.concat([request, chunk])
      const end = request.indexOf('\r\n\r\n') + 4
      const length = Number(/content-length: (\d+)/i.exec(request.subarray(0, end))?.[1])
      if (end < 4 || request.length < end + length) continue
      // The service answers to no name but its own.
      const head = request.subarray(0, end).toString('latin1').replace(/^host: .*$/im, `Host: 127.0.0.1:${servicePort}`)
      service.write(Buffer.concat([Buffer.from(head, 'latin1'), request.subarray(end, -1)]))
      holding()
      await released
      service.write(request.subarray(-1))
      return
    }
  })
  proxy.listen(0, '127.0.0.1')
  await once(proxy, 'listening')
  t.after(() => {
    for (const socket of sockets) socket.destroy()
    proxy.close()
  })
  return { port: proxy.address().port, held, release }
}

/** The status of a job sent to the service itself. */
async function direct(port, key) {
  const sent = request({
    host: '127.0.0.1',
    port,
    method: 'POST',
    agent: false,
    headers: {
      'Host': `127.0.0.1:${port}`,
      'Content-Type': 'application/octet-stream',
      'Content-Length': 0,
      'X-Accord-Job-Key': key,
      'X-Accord-Filename': 'direct.txt',
    },
  })
  const answered = once(sent, 'response')
  sent.end()
  const [answer] = await answered
  answer.resume()
  return answer.statusCode
}

withEachExecutor('a shutdown lets the job under way finish', async (t, executor, dbPath) => {
  const service = await startService(t, executor, dbPath, ['--max-active', '1', '--max-queue', '1'])
  const proxy = await holdingTheLastByte(t, service.port)
  const ui = await openPage(t, proxy.port, dbPath)
  await ui.choose()
  await ui.submit()
  await proxy.held
  // One of these waits behind the page's job. The other finds no place left,
  // which shows that the page's job and the one that waits hold theirs.
  const others = [direct(service.port, 'other-1'), direct(service.port, 'other-2')]
  assert.equal(await Promise.race(others), 503)

  service.stop()
  // The one that waits is refused only once the shutdown has begun.
  assert.deepEqual(await Promise.all(others), [503, 503])
  await ui.phase('loading')
  proxy.release()
  await ui.phase('succeeded')
  await service.exited()
  assert.equal(onlyJob(dbPath).key, ui.keys[0])
})
