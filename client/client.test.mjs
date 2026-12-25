// Drives the client in a real browser and compares every step with the state
// machines it was built from, running in Node.
// Usage: node --test client/client.test.mjs
// Set ACCORD_BROWSER to choose the browser. The build reads ACCORD_Z3 and ACCORD_CVC5.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { existsSync } from 'node:fs'
import { mkdtemp, rm } from 'node:fs/promises'
import { createServer, request } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, test } from 'node:test'
import { pathToFileURL } from 'node:url'
import { buildStateModule } from './build.mjs'
import { startStubServer } from './stub-server.mjs'

const TIMEOUT = 60_000
const WAIT = 10_000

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

let folder, stateJsPath, accord, browser

before(async () => {
  folder = await mkdtemp(join(tmpdir(), 'accord-client-test-'))
  // The page and this file run the same compiled module.
  stateJsPath = await buildStateModule(join(folder, 'state.mjs'))
  accord = await import(pathToFileURL(stateJsPath).href)
  browser = await playwright().chromium.launch({ executablePath: browserPath() })
}, { timeout: 180_000 })

after(async () => {
  await browser?.close()
  if (folder) await rm(folder, { recursive: true, force: true })
})

const FILE = { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('one two\nthree\n') }
const COUNTS = { lines: 2, words: 3, chars: 14, bytes: 14 }
const rowName = row => `Job #${row.id}, ${row.filename}, ${row.lines} lines, ${row.words} words, ${row.bytes} bytes`

// Every place the focus may be: the element's role and accessible name, and
// whether it is inside #runner-region.
const FILE_INPUT = { id: 'job-file', role: 'button', name: 'Choose input file', inRunner: true }
const SUBMIT = { id: 'btn-submit', role: 'button', name: 'Submit job', inRunner: true }
const CANCEL = { id: 'btn-cancel', role: 'button', name: 'Cancel job', inRunner: true }
const DETAILS = { id: 'details-heading', role: 'heading', name: 'Job Details', inRunner: false }
const historyRow = row => ({ role: 'button', name: rowName(row), inRunner: false })
const TARGETS = { submit_button: SUBMIT, details_heading: DETAILS }

/** What the page must show, worked out in Node from the compiled machines and
 * never read from the page. Each method is one step of the page's contract. */
class Reference {
  submission = accord.initial()
  history = accord.initialHistory(0)
  rows = []
  status = ''
  error = ''
  /** Undefined until the user first focuses something. */
  focus = undefined
  log = []

  submissionEvent(event, ...args) {
    this.submission = accord[event](this.submission, ...args)
    this.log.push({ machine: 'Submission', event, args, state: this.submission })
  }

  historyEvent(event, ...args) {
    this.history = accord[event](this.history, ...args)
    this.log.push({ machine: 'History', event, args, state: this.history })
  }

  message() {
    return `Job #${this.submission.job}: ${accord.statusSummary(this.submission.phase)}`
  }

  moveFocus() {
    const target = accord.focusAfter(this.submission.phase, this.focus?.inRunner ?? true)
    if (target !== 'stay') this.focus = TARGETS[target]
    return target
  }

  loaded(rows) {
    this.rows = [...rows]
    this.historyEvent('sync', rows.length)
  }

  chosen() {
    this.submissionEvent('chooseFile')
    this.status = accord.statusSummary(this.submission.phase)
    this.error = ''
  }

  submitted() {
    this.submissionEvent('submit')
    this.status = this.message()
    this.error = ''
  }

  /** Cancelled, and the history loaded again as `rows`. */
  cancelled(rows) {
    this.submissionEvent('cancel')
    this.status = this.message()
    this.error = ''
    this.moveFocus()
    this.loaded(rows)
  }

  succeeded(row) {
    this.submissionEvent('finishSuccess', this.submission.active)
    this.historyEvent('recordSaved')
    this.rows.unshift(row)
    this.error = ''
    this.status = this.moveFocus() === 'stay' ? this.message() : ''
  }

  failed(reason) {
    this.submissionEvent('finishFailure', this.submission.active)
    this.status = ''
    this.error = `Job #${this.submission.job}: Count failed — ${reason}`
    this.moveFocus()
  }

  selected(index) {
    this.historyEvent('selectRow', index)
  }
}

/** Opens the client on its own host. `posts.next()` gives the next job the
 * host receives, whose answer waits until the test settles it. */
async function open(t, { rows = [], context: options = {}, init } = {}) {
  const arrived = []
  const waiting = []
  const posts = {
    count: 0,
    next: () => arrived.length ? Promise.resolve(arrived.shift()) : new Promise(resolve => waiting.push(resolve)),
  }
  const host = await startStubServer({
    stateJsPath,
    rows,
    onPost(job) {
      posts.count++
      const { promise, resolve, reject } = Promise.withResolvers()
      const post = {
        job,
        row: { id: job.id, filename: job.filename, ...job.counts },
        save: () => resolve(),
        fail: reason => reject(new Error(reason)),
      }
      if (waiting.length) waiting.shift()(post)
      else arrived.push(post)
      return promise
    },
  })
  t.after(() => host.close())
  const context = await browser.newContext(options)
  t.after(() => context.close())
  const page = await context.newPage()
  page.setDefaultTimeout(WAIT)
  const problems = []
  page.on('pageerror', error => problems.push(String(error)))
  page.on('console', message => {
    if (/Content Security Policy/.test(message.text())) problems.push(message.text())
  })
  // Playwright stops the system's own chooser only while something listens, so
  // one listener stays for the whole test.
  page.on('filechooser', () => {})
  if (init) await page.addInitScript(init)
  const cdp = await context.newCDPSession(page)
  await cdp.send('Accessibility.enable')
  await page.goto(host.url)
  const reference = new Reference()
  reference.loaded(host.rows)
  const button = target => page.getByRole('button', { name: target.name, exact: true })
  const ui = { page, cdp, host, posts, reference, problems, button, submit: button(SUBMIT), cancel: button(CANCEL) }
  await assertMatchesAccordState(ui, 'the page has loaded')
  return ui
}

/** The page's accessibility tree as Blink computes it, with a lookup by DOM id. */
async function accessibilityTree(cdp) {
  const { nodes } = await cdp.send('Accessibility.getFullAXTree')
  const byId = new Map(nodes.map(node => [node.nodeId, node]))
  const exposed = nodes.filter(node => !node.ignored)
  const property = (node, name) => {
    const found = node.properties?.find(entry => entry.name === name)?.value
    // Blink sends some booleans as 1.
    return /^boolean/.test(found?.type) ? Boolean(found.value) : found?.value
  }
  const text = node => node.role?.value === 'StaticText'
    ? node.name.value
    : (node.childIds ?? []).map(id => text(byId.get(id))).join('')
  return {
    property,
    text,
    withRole: role => exposed.filter(node => node.role?.value === role),
    /** The one exposed node with this role and name. */
    one(role, name) {
      const found = exposed.filter(node => node.role?.value === role && (name === undefined || node.name?.value === name))
      assert.equal(found.length, 1, `one ${role}${name === undefined ? '' : ` named ${name}`} in the accessibility tree`)
      return found[0]
    },
    focused: exposed.filter(node => property(node, 'focused') && node.role?.value !== 'RootWebArea'),
  }
}

/** Waits until the page has taken as many steps as the reference, then
 * requires the machines, the DOM and the accessibility tree all to agree. */
async function assertMatchesAccordState({ page, cdp, reference, problems, submit, cancel }, step) {
  const { submission, history } = reference
  const at = what => `after ${step}: ${what}`

  // A step's events, rendering and focus happen in one task, so the page is
  // never seen between them.
  await page.waitForFunction(length => window.__accordUiState?.().log.length >= length, reference.log.length)
    .catch(async error => {
      const log = await page.evaluate(() => window.__accordUiState?.().log.map(entry => entry.event))
      throw new Error(at(`expected ${reference.log.map(entry => entry.event)}, the page gave ${log}`), { cause: error })
    })
  assert.deepEqual(await page.evaluate(() => window.__accordUiState()), { submission, history, log: reference.log }, at('machines'))

  const canSubmit = accord.canSubmit(submission)
  const canCancel = accord.canCancel(submission)
  const busy = accord.isBusy(submission)
  assert.equal(await submit.getAttribute('aria-disabled'), String(!canSubmit), at('Submit aria-disabled'))
  assert.equal(await cancel.getAttribute('aria-disabled'), String(!canCancel), at('Cancel aria-disabled'))

  const dom = await page.evaluate(() => {
    const byId = id => document.getElementById(id)
    const active = document.activeElement
    return {
      busy: byId('runner-region').getAttribute('aria-busy'),
      status: byId('status-live').textContent,
      error: byId('error-live').textContent,
      native: document.querySelectorAll(':disabled').length,
      current: [...document.querySelectorAll('#history-list button')].map(row => row.getAttribute('aria-current')),
      emptyHidden: byId('history-empty').hidden,
      details: [...document.querySelectorAll('#details-body dd')].map(value => value.textContent),
      onBody: active === null || active === document.body,
      activeId: active?.id,
    }
  })
  assert.equal(dom.busy, String(busy), at('aria-busy'))
  assert.equal(dom.status, reference.status, at('#status-live'))
  assert.equal(dom.error, reference.error, at('#error-live'))
  assert.equal(dom.native, 0, at('natively disabled controls, which would drop the focus'))
  assert.deepEqual(dom.current, reference.rows.map((_, index) => String(index === history.selected)), at('aria-current'))
  assert.equal(history.rows, reference.rows.length, at('rows counted'))
  assert.equal(dom.emptyHidden, !accord.isEmpty(history), at('empty history text'))
  const shown = reference.rows[history.selected]
  assert.deepEqual(dom.details,
    shown ? [`#${shown.id}`, shown.filename, ...[shown.lines, shown.words, shown.chars, shown.bytes].map(String)] : [], at('details'))

  const tree = await accessibilityTree(cdp)
  const { property } = tree
  const status = tree.one('status')
  assert.equal(property(status, 'live'), 'polite', at('status live'))
  assert.equal(property(status, 'atomic'), true, at('status atomic'))
  assert.equal(tree.text(status), reference.status, at('status text exposed'))
  const alert = tree.one('alert')
  assert.equal(property(alert, 'live'), 'assertive', at('alert live'))
  assert.equal(property(alert, 'atomic'), true, at('alert atomic'))
  assert.equal(tree.text(alert), reference.error, at('alert text exposed'))
  assert.equal(property(tree.one('region', 'Accord File Counter'), 'busy') ?? false, busy, at('region busy'))
  assert.equal(property(tree.one('button', accord.submitLabel()), 'disabled') ?? false, !canSubmit, at('Submit disabled'))
  assert.equal(property(tree.one('button', accord.cancelLabel()), 'disabled') ?? false, !canCancel, at('Cancel disabled'))
  for (const row of reference.rows) tree.one('button', rowName(row))

  const { focus } = reference
  if (focus) {
    assert.equal(dom.onBody, false, at('the focus fell to the body'))
    if (focus.id) assert.equal(dom.activeId, focus.id, at('focused element'))
    assert.deepEqual(tree.focused.map(node => [node.role.value, node.name.value]), [[focus.role, focus.name]], at('focus exposed'))
  } else {
    assert.equal(dom.onBody, true, at('the page took the focus before the user did'))
  }
  assert.deepEqual(problems, [], at('page errors'))
}

/** Chooses `FILE` in the chooser that `act` opens. */
async function chooseFile(ui, act) {
  const [chooser] = await Promise.all([ui.page.waitForEvent('filechooser'), act()])
  await chooser.setFiles(FILE)
  ui.reference.focus = FILE_INPUT
  ui.reference.chosen()
  await assertMatchesAccordState(ui, 'choosing a file')
}

/** Clicks the input beside its built-in button. A click on that button focuses
 * a part of the input that Blink leaves out of the accessibility tree. */
const chooseByPointer = ui => chooseFile(ui, async () => {
  const input = ui.page.getByLabel('Choose input file')
  const { width, height } = await input.boundingBox()
  await input.click({ position: { x: width - 12, y: height / 2 } })
})

async function submitByPointer(ui) {
  await ui.submit.click()
  ui.reference.focus = SUBMIT
  ui.reference.submitted()
  const post = await ui.posts.next()
  await assertMatchesAccordState(ui, 'submitting')
  return post
}

test('pointer: a job goes through every state as the machines do', { timeout: TIMEOUT }, async t => {
  const ui = await open(t)
  const { page, host, reference, submit, cancel } = ui
  assert.equal(reference.submission.phase, 'empty')

  // Neither button does anything yet, but both keep the focus they are given.
  await submit.click({ force: true })
  reference.focus = SUBMIT
  await assertMatchesAccordState(ui, 'clicking Submit with no file')
  await cancel.click({ force: true })
  reference.focus = CANCEL
  await assertMatchesAccordState(ui, 'clicking Cancel with no job')

  await chooseByPointer(ui)
  assert.equal(reference.submission.phase, 'ready')

  const first = await submitByPointer(ui)
  assert.equal(reference.submission.phase, 'loading')
  assert.deepEqual(first.job.counts, COUNTS)

  // The host saved the result, but its answer hasn't come: only loading the
  // history again can show it.
  host.rows.unshift(first.row)
  await cancel.click()
  reference.cancelled([first.row])
  await assertMatchesAccordState(ui, 'cancelling')
  assert.equal(reference.submission.phase, 'cancelled')
  assert.equal(reference.focus, SUBMIT)

  const second = await submitByPointer(ui)
  second.fail('The disk is full.')
  reference.failed('The disk is full.')
  await assertMatchesAccordState(ui, 'the server answered 500')
  assert.equal(reference.submission.phase, 'failed')
  assert.equal(reference.focus, SUBMIT)

  const third = await submitByPointer(ui)
  third.save()
  reference.succeeded(third.row)
  await assertMatchesAccordState(ui, 'the server answered 200')
  assert.equal(reference.submission.phase, 'succeeded')
  assert.equal(reference.focus, DETAILS)

  await page.getByRole('button', { name: rowName(first.row), exact: true }).click()
  reference.focus = historyRow(first.row)
  reference.selected(1)
  await assertMatchesAccordState(ui, 'choosing an older result')
})

test('keyboard: the same walk needs no pointer', { timeout: TIMEOUT }, async t => {
  const ui = await open(t)
  const { page, host, posts, reference } = ui
  const press = async (key, focus) => {
    await page.keyboard.press(key)
    if (!focus) return
    reference.focus = focus
    await assertMatchesAccordState(ui, `pressing ${key}`)
  }
  const submit = async key => {
    await press(key)
    reference.submitted()
    const post = await posts.next()
    await assertMatchesAccordState(ui, `submitting with ${key}`)
    return post
  }

  await press('Tab', FILE_INPUT)
  await chooseFile(ui, () => press('Enter'))
  await press('Tab', SUBMIT)
  const first = await submit('Enter')

  host.rows.unshift(first.row)
  await press('Tab', CANCEL)
  await press('Escape')
  reference.cancelled([first.row])
  await assertMatchesAccordState(ui, 'cancelling with Escape')
  assert.equal(reference.focus, SUBMIT)

  // Space opens the file chooser too, and Shift+Tab goes back to it.
  await press('Shift+Tab', FILE_INPUT)
  await chooseFile(ui, () => press('Space'))
  await press('Tab', SUBMIT)
  const second = await submit('Space')
  second.fail('The disk is full.')
  reference.failed('The disk is full.')
  await assertMatchesAccordState(ui, 'the server answered 500')
  assert.equal(reference.focus, SUBMIT)

  const third = await submit('Enter')
  await press('Tab', CANCEL)
  await press('Space')
  reference.cancelled([first.row])
  await assertMatchesAccordState(ui, 'cancelling with Space')
  third.fail('Nobody is waiting.')

  const fourth = await submit('Enter')
  fourth.save()
  reference.succeeded(fourth.row)
  await assertMatchesAccordState(ui, 'the server answered 200')
  assert.equal(reference.focus, DETAILS)

  await press('Escape', historyRow(fourth.row))
  await press('Tab', historyRow(first.row))
  await press('Enter')
  reference.selected(1)
  await assertMatchesAccordState(ui, 'choosing an older result with Enter')
  // Nothing to cancel and no details to leave.
  await press('Escape', historyRow(first.row))
  await press('Shift+Tab', historyRow(fourth.row))
  await press('Space')
  reference.selected(0)
  await assertMatchesAccordState(ui, 'choosing the newest result with Space')
})

/** Makes the page's jobs ignore their abort, so a late answer does reach the
 * page, and counts the answers it has finished handling. */
function ignoreAborts() {
  const original = window.fetch
  window.__answersHandled = 0
  window.fetch = async (url, { signal, ...options }) => {
    const response = await original(url, options)
    if (options.method === 'POST') {
      const json = response.json.bind(response)
      response.json = () => json().finally(() => {
        // A new task runs once the page's own handling of the answer is over.
        const { port1, port2 } = new MessageChannel()
        port1.onmessage = () => { window.__answersHandled++ }
        port2.postMessage(undefined)
      })
    }
    return response
  }
}

for (const reaches of [false, true]) {
  for (const outcome of ['saved', 'failed']) {
    for (const when of ['is counting', 'has succeeded']) {
      test(`a cancelled job ${outcome} late${reaches ? ', with its answer reaching the page,' : ''} changes nothing while the next ${when}`, { timeout: TIMEOUT }, async t => {
        const ui = await open(t, { init: reaches ? ignoreAborts : undefined })
        const { page, reference, submit, cancel } = ui
        await chooseByPointer(ui)
        const first = await submitByPointer(ui)
        await cancel.click()
        reference.cancelled([])
        await assertMatchesAccordState(ui, 'cancelling the first job')
        const second = await submitByPointer(ui)

        const finishSecond = async () => {
          second.save()
          reference.succeeded(second.row)
          await assertMatchesAccordState(ui, 'the second job succeeded')
        }
        if (when === 'has succeeded') {
          await finishSecond()
          // From here an answer taken for the current one would move the focus.
          await submit.focus()
          reference.focus = SUBMIT
        }
        const handled = reaches ? await page.evaluate(() => window.__answersHandled) : 0
        if (outcome === 'saved') first.save()
        else first.fail('Too late.')
        if (reaches) await page.waitForFunction(count => window.__answersHandled > count, handled)
        // The host has settled the first job by the time it answers this.
        else await page.evaluate(() => fetch('/api/jobs', { headers: { 'X-Accord-Client': '1' } }).then(response => response.json()))
        await assertMatchesAccordState(ui, 'the first job’s late answer')
        assert.equal(reference.error, '')
        if (when === 'is counting') await finishSecond()
      })
    }
  }
}

test('a held Enter and a double click do not cancel the job just submitted', { timeout: TIMEOUT }, async t => {
  const ui = await open(t)
  const { page, posts, reference, submit, cancel } = ui
  await chooseByPointer(ui)
  // What Cancel received, so the guards can't pass for want of an event.
  await page.evaluate(() => {
    window.__received = []
    const button = document.getElementById('btn-cancel')
    button.addEventListener('keydown', event => window.__received.push(`${event.key} repeat=${event.repeat}`), true)
    button.addEventListener('click', event => window.__received.push(`click detail=${event.detail}`), true)
  })
  const received = () => page.evaluate(() => window.__received.splice(0))

  await submit.focus()
  await page.keyboard.down('Enter')
  reference.focus = SUBMIT
  reference.submitted()
  await posts.next()
  await assertMatchesAccordState(ui, 'pressing Enter on Submit')
  await page.keyboard.down('Enter')
  await assertMatchesAccordState(ui, 'holding Enter on Submit')
  await cancel.focus()
  reference.focus = CANCEL
  await page.keyboard.down('Enter')
  await assertMatchesAccordState(ui, 'holding Enter as the focus reaches Cancel')
  await page.keyboard.up('Enter')
  assert.deepEqual(await received(), ['Enter repeat=true'])

  const box = await cancel.boundingBox()
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
  await page.mouse.down({ clickCount: 2 })
  await page.mouse.up({ clickCount: 2 })
  assert.deepEqual(await received(), ['click detail=2'])
  await assertMatchesAccordState(ui, 'the second click of a double click on Cancel')
  assert.equal(reference.submission.phase, 'loading')

  // A fresh press does cancel.
  await page.keyboard.press('Enter')
  assert.deepEqual(await received(), ['Enter repeat=false', 'click detail=0'])
  reference.cancelled([])
  await assertMatchesAccordState(ui, 'pressing Enter on Cancel')
})

test('a job that ends in the background leaves the focus where the user put it', { timeout: TIMEOUT }, async t => {
  const saved = { id: 1, filename: 'earlier.txt', lines: 4, words: 9, chars: 40, bytes: 41 }
  const ui = await open(t, { rows: [saved] })
  const { page, reference } = ui
  await chooseByPointer(ui)
  const toHistory = async () => {
    await page.keyboard.press('Tab')
    await page.keyboard.press('Tab')
  }

  const first = await submitByPointer(ui)
  await toHistory()
  reference.focus = historyRow(saved)
  await assertMatchesAccordState(ui, 'moving to a saved result')
  first.save()
  reference.succeeded(first.row)
  await assertMatchesAccordState(ui, 'the job succeeded in the background')
  assert.equal(reference.status, 'Job #1: Count saved.')

  const second = await submitByPointer(ui)
  await toHistory()
  reference.focus = historyRow(first.row)
  second.fail('The disk is full.')
  reference.failed('The disk is full.')
  await assertMatchesAccordState(ui, 'the job failed in the background')
  assert.deepEqual(reference.focus, historyRow(first.row))
})

/** Records layout shifts, those right after input included. */
function watchShifts() {
  const shift = { all: 0, outsideList: 0 }
  const inList = ({ node }) => (node instanceof Element ? node : node?.parentElement)?.closest('#history-list li')
  const add = entries => {
    for (const { value, sources } of entries) {
      shift.all += value
      if (!sources.length || !sources.every(inList)) shift.outsideList += value
    }
  }
  const observer = new PerformanceObserver(list => add(list.getEntries()))
  observer.observe({ type: 'layout-shift' })
  /** The shift so far, once the frames so far are painted. */
  window.__shift = async () => {
    for (let i = 0; i < 2; i++) await new Promise(resolve => requestAnimationFrame(resolve))
    add(observer.takeRecords())
    return { ...shift }
  }
}

for (const width of [1280, 320]) {
  test(`at ${width} CSS px targets are large enough, nothing overflows and nothing moves`, { timeout: TIMEOUT }, async t => {
    // One long word, which must wrap rather than widen the page.
    const saved = { id: 1, filename: `${'long'.repeat(30)}.txt`, lines: 2, words: 3, chars: 14, bytes: 14 }
    const ui = await open(t, { rows: [saved], init: watchShifts, context: { viewport: { width, height: 800 } } })
    const { page, reference, cancel } = ui
    const shift = () => page.evaluate(() => window.__shift())
    const loading = await shift() // Loading isn't a transition.
    const check = async step => {
      const { small, targets, scrollWidth, clientWidth } = await page.evaluate(() => {
        const targets = [...document.querySelectorAll('button, input, a[href], select, textarea')]
        return {
          targets: targets.length,
          small: targets.filter(target => {
            const { width, height } = target.getBoundingClientRect()
            return width < 24 || height < 24
          }).map(target => target.outerHTML),
          scrollWidth: document.documentElement.scrollWidth,
          clientWidth: document.documentElement.clientWidth,
        }
      })
      assert.equal(targets, 3 + reference.rows.length, step)
      assert.deepEqual(small, [], `${step}: targets under 24 by 24 CSS px`)
      assert.ok(scrollWidth <= clientWidth, `${step}: ${scrollWidth} px of content in ${clientWidth} px`)
      const { all, outsideList } = await shift()
      const outside = outsideList - loading.outsideList
      assert.ok(outside < 0.01, `${step}: layout shift of ${outside}`)
      // A new result goes first, so older rows move down inside the list's
      // fixed height. On a narrow screen that alone is more than 0.01.
      if (width === 1280) assert.ok(all - loading.all < 0.01, `${step}: layout shift of ${all - loading.all} with the list's`)
    }
    await check('empty')
    await chooseByPointer(ui)
    await check('ready')
    await submitByPointer(ui)
    await check('loading')
    await cancel.click()
    reference.cancelled([saved])
    await assertMatchesAccordState(ui, 'cancelling')
    await check('cancelled')
    const second = await submitByPointer(ui)
    second.fail('The disk is full.')
    reference.failed('The disk is full.')
    await assertMatchesAccordState(ui, 'failing')
    await check('failed')
    const third = await submitByPointer(ui)
    third.save()
    reference.succeeded(third.row)
    await assertMatchesAccordState(ui, 'succeeding')
    await check('succeeded')

    // The browser does report a shift when there is one.
    const { outsideList } = await shift()
    await page.evaluate(() => {
      scrollTo(0, 0)
      document.getElementById('runner-region').style.marginTop = '200px'
    })
    assert.ok((await shift()).outsideList - outsideList > 0.01, 'layout shifts are observed')
  })
}

/** Counts every transition and animation that starts. */
function watchMotion() {
  window.__motion = 0
  for (const type of ['transitionrun', 'animationstart']) addEventListener(type, () => { window.__motion++ }, true)
}

test('reduced motion leaves no animation running', { timeout: TIMEOUT }, async t => {
  for (const reducedMotion of ['no-preference', 'reduce']) {
    const ui = await open(t, { init: watchMotion, context: { reducedMotion } })
    const { page, reference, cancel } = ui
    await chooseByPointer(ui)
    await submitByPointer(ui)
    await cancel.hover()
    if (reducedMotion === 'no-preference') {
      // There is motion to reduce, and this sees it.
      await page.waitForFunction(() => window.__motion > 0)
      continue
    }
    const still = async step => {
      const motion = await page.evaluate(async () => {
        for (let i = 0; i < 2; i++) await new Promise(resolve => requestAnimationFrame(resolve))
        return [window.__motion, document.getAnimations().length]
      })
      assert.deepEqual(motion, [0, 0], step)
    }
    await still('loading')
    await cancel.click()
    reference.cancelled([])
    await assertMatchesAccordState(ui, 'cancelling')
    await still('cancelled')
    const second = await submitByPointer(ui)
    second.fail('The disk is full.')
    reference.failed('The disk is full.')
    await assertMatchesAccordState(ui, 'failing')
    await still('failed')
    const third = await submitByPointer(ui)
    third.save()
    reference.succeeded(third.row)
    await assertMatchesAccordState(ui, 'succeeding')
    await still('succeeded')
  }
})

/** Sends a request with exactly these headers, which `fetch` would not. */
async function send(host, { method = 'GET', path = '/', headers = {}, body } = {}) {
  const outgoing = request({ host: '127.0.0.1', port: host.port, method, path, headers, agent: false })
  outgoing.end(body)
  const [response] = await once(outgoing, 'response')
  response.resume()
  await once(response, 'end')
  return response
}

test('the host answers only its own page', { timeout: TIMEOUT }, async t => {
  const posts = []
  const host = await startStubServer({ stateJsPath, onPost: job => { posts.push(job.filename) } })
  t.after(() => host.close())
  const page = await send(host)
  assert.equal(page.statusCode, 200)
  assert.equal(page.headers['content-type'], 'text/html; charset=utf-8')
  const policy = new Map(page.headers['content-security-policy'].split(';').map(directive => {
    const [name, ...values] = directive.trim().split(/\s+/)
    return [name, values.join(' ')]
  }))
  for (const [name, value] of Object.entries({
    'default-src': "'none'", 'script-src': "'self'", 'style-src': "'self'", 'connect-src': "'self'",
    'object-src': "'none'", 'base-uri': "'none'", 'form-action': "'none'", 'frame-ancestors': "'none'",
  })) assert.equal(policy.get(name), value, name)
  for (const path of ['/', '/style.css', '/app.js', '/state.js']) {
    const { statusCode, headers } = await send(host, { path })
    assert.equal(statusCode, 200, path)
    assert.equal(headers['x-content-type-options'], 'nosniff', path)
    assert.equal(headers['cross-origin-resource-policy'], 'same-origin', path)
    if (path.endsWith('.js')) assert.equal(headers['content-type'], 'text/javascript; charset=utf-8', path)
  }

  const own = {
    'Host': `127.0.0.1:${host.port}`,
    'Origin': host.url,
    'Sec-Fetch-Site': 'same-origin',
    'Content-Type': 'application/octet-stream',
    'X-Accord-Client': '1',
    'X-Accord-Filename': 'notes.txt',
  }
  const post = (changes = {}, method = 'POST') => {
    const headers = { ...own, 'X-Accord-Job-Key': crypto.randomUUID(), ...changes }
    for (const name in headers) if (headers[name] === undefined) delete headers[name]
    return send(host, { method, path: '/api/jobs', headers, body: method === 'POST' ? 'x' : undefined })
  }
  for (const [name, status, changes, method] of [
    ['a foreign Host', 403, { Host: 'attacker.example' }],
    ['localhost as the Host', 403, { Host: `localhost:${host.port}` }],
    ['another port as the Host', 403, { Host: '127.0.0.1:1' }],
    ['a foreign Origin', 403, { Origin: 'https://attacker.example' }],
    ['a null Origin', 403, { Origin: 'null' }],
    ['no Origin', 403, { Origin: undefined }],
    ['a same-site page', 403, { 'Sec-Fetch-Site': 'same-site' }],
    ['a cross-site page', 403, { 'Sec-Fetch-Site': 'cross-site' }],
    ['a request no page made', 403, { 'Sec-Fetch-Site': 'none' }],
    ['no Sec-Fetch-Site', 403, { 'Sec-Fetch-Site': undefined }],
    ['no client header', 403, { 'X-Accord-Client': undefined }],
    ['a form’s content type', 415, { 'Content-Type': 'text/plain' }],
    ['no content type', 415, { 'Content-Type': undefined }],
    ['a preflight', 403, { 'Access-Control-Request-Method': 'POST', 'Access-Control-Request-Headers': 'x-accord-client' }, 'OPTIONS'],
    ['a cross-site list', 403, { 'Sec-Fetch-Site': 'cross-site' }, 'GET'],
  ]) {
    const { statusCode, headers } = await post(changes, method)
    assert.equal(statusCode, status, name)
    assert.deepEqual(Object.keys(headers).filter(header => header.startsWith('access-control-')), [], name)
  }
  assert.equal((await send(host, { headers: { Host: 'attacker.example' } })).statusCode, 403, 'the page under another name')
  assert.equal((await send(host, { headers: { 'Sec-Fetch-Site': 'cross-site' } })).statusCode, 403, 'the page from another site')
  assert.deepEqual(posts, [], 'no refused job ran')

  // The same request with nothing wrong is served.
  assert.equal((await post()).statusCode, 200)
  assert.deepEqual(posts, ['notes.txt'])
})

test('the browser keeps other pages and injected scripts out', { timeout: TIMEOUT }, async t => {
  const { page, host, posts } = await open(t)
  // Read by a listener, as the violation must not reach the page's own console check.
  const blocked = await page.evaluate(() => new Promise(resolve => {
    document.addEventListener('securitypolicyviolation', event => {
      resolve({ directive: event.effectiveDirective, ran: window.__injected === true })
    }, { once: true })
    const script = document.createElement('script')
    script.textContent = 'window.__injected = true'
    document.head.append(script)
  }))
  assert.deepEqual(blocked, { directive: 'script-src-elem', ran: false })

  // Another port is the same site, and `localhost` another one.
  const foreign = createServer((_, response) => response.setHeader('Content-Type', 'text/html').end('<!doctype html><title>Foreign</title>'))
  foreign.listen(0, '127.0.0.1')
  await once(foreign, 'listening')
  t.after(() => { foreign.close(); foreign.closeAllConnections() })
  const reached = []
  host.server.on('request', incoming => reached.push([incoming.method, incoming.headers['sec-fetch-site']]))
  for (const [name, site] of [['127.0.0.1', 'same-site'], ['localhost', 'cross-site']]) {
    const other = await page.context().newPage()
    await other.goto(`http://${name}:${foreign.address().port}/`)
    const answers = await other.evaluate(async url => {
      const attempt = options => fetch(url, { method: 'POST', body: 'x', ...options }).then(() => 'answered', () => 'refused')
      return [await attempt({ mode: 'no-cors' }), await attempt({ headers: { 'X-Accord-Client': '1' } })]
    }, `${host.url}/api/jobs`)
    // The browser hides the first answer from the page and stops the second at its preflight.
    assert.deepEqual(answers, ['refused', 'refused'], name)
    assert.deepEqual(reached.splice(0), [['POST', site], ['OPTIONS', site]], name)
    await other.close()
  }
  assert.equal(posts.count, 0)
  assert.deepEqual(host.rows, [])
})
