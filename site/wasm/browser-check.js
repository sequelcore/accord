import assert from 'node:assert/strict'
import { once } from 'node:events'
import { test } from 'node:test'
import { chromium } from 'playwright-core'
import { browserAssets, docsServer, editorInputs } from '../server.js'
import { notices, solverFiles } from './distribution.js'
import { check } from '../check.js'
import { faultId as fault, fixedId as fixed, lessons, programs, read } from '../docs.js'

test('static distribution includes notices and matching solver materials', () => {
  const { text, rust } = notices(editorInputs)
  for (const name of ['Softonic', '@codemirror/view', '@fontsource-variable/geist-mono', 'z3-solver', 'sha2 v']) {
    assert.ok(text.includes(name), name)
  }
  assert.match(rust, /Rust Standard Library/i)
  const assets = browserAssets()
  const files = solverFiles(assets)
  const page = read('wasm/licenses.html')
  for (const [name, data] of files) {
    assert.ok(page.includes('/licenses/' + name), name)
    assert.ok(data.length <= 25 * 1024 ** 2)
  }
  assert.match(files.get('cvc5-notices.txt').toString(), /GNU LESSER GENERAL PUBLIC LICENSE/)
  assets.set('/wasm/cvc5.js', ['text/javascript', Buffer.from('stale')])
  assert.throws(() => solverFiles(assets), /Rebuild cvc5/)
})

test('cursor help follows edits without checking shared code or starting solvers', async t => {
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  t.after(() => browser.close())
  const tab = await browser.newPage({ hasTouch: true })
  tab.setDefaultTimeout(10000)
  const source = [
    'fn positive(n: i32) -> Bool',
    '    intent "Check whether n exceeds zero."',
    '    ensures result implies n > 0',
    '{ n > 0 }',
    'example positive(n: 1) == true',
    '// ensures',
  ].join('\n')
  const requests = []
  tab.on('request', request => requests.push(request.url()))
  await tab.goto('http://127.0.0.1:' + server.address().port + '/playground#src=' + encodeURIComponent(source))
  const help = tab.locator('.word-help')
  const editor = tab.locator('.cm-content')
  const keyword = editor.getByText('ensures', { exact: true })
  await keyword.hover()
  assert.match(await help.innerText(), /must satisfy/)
  await editor.press('ControlOrMeta+End')
  await editor.press('ArrowLeft')
  await editor.press('F1')
  await help.waitFor({ state: 'hidden' })
  await editor.press('ArrowUp')
  await editor.press('Home')
  for (let i = 0; i < 10; i++) await tab.keyboard.press('ArrowRight')
  await tab.keyboard.press('F1')
  assert.match(await help.innerText(), /positive\(n: i32\) -> Bool/)
  assert.match(await help.innerText(), /Check whether n exceeds zero/)
  assert.equal(await help.locator('button').evaluate(el => el === document.activeElement), true)
  await tab.keyboard.press('Escape')
  await help.waitFor({ state: 'hidden' })
  await tab.keyboard.press('F1')
  await help.locator('button').click()
  assert.equal(await tab.evaluate(() => getSelection().toString()), source.split('\n')[0])
  await tab.keyboard.insertText('fn other(n: i32) -> Bool')
  await help.waitFor({ state: 'hidden' })
  await editor.press('ControlOrMeta+Home')
  for (let i = 0; i < 5; i++) await tab.keyboard.press('ArrowRight')
  await tab.keyboard.press('F1')
  assert.match(await help.innerText(), /fn other/)
  await tab.keyboard.press('Escape')
  await tab.setViewportSize({ width: 390, height: 844 })
  await tab.locator('#theme').click()
  await keyword.tap()
  assert.match(await help.innerText(), /must satisfy/)
  assert.equal(await help.locator('a').getAttribute('href'), '/contracts#clauses')
  await editor.press('ArrowRight')
  assert.equal(await help.isVisible(), true)
  assert.equal(await tab.locator('#output').textContent(), '')
  assert.equal(requests.some(url => /\/check$|\/wasm\/(z3|cvc5)/.test(url)), false)
})

test('the source, editor and checker load independently of site navigation', async t => {
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  t.after(() => browser.close())
  const tab = await browser.newPage()
  tab.setDefaultTimeout(10000)
  const editor = Promise.withResolvers()
  const solver = Promise.withResolvers()
  const requests = []
  tab.on('request', request => requests.push(new URL(request.url()).pathname))
  await tab.route('**/app.js', route => route.abort())
  await tab.route('**/playground.js', async route => {
    await editor.promise
    await route.continue()
  })
  await tab.route('**/wasm/z3.gz', async route => {
    await solver.promise
    await route.continue()
  })
  const url = 'http://127.0.0.1:' + server.address().port + '/playground'
  const preview = tab.locator('#source pre')
  const shared = '</pre><img src="unexpected">'
  await tab.goto(url + '#src=' + encodeURIComponent(shared), { waitUntil: 'commit' })
  assert.equal(await preview.textContent(), shared)
  assert.equal(await tab.locator('#source img').count(), 0)
  assert.match(await tab.locator('#status').innerText(), /Review shared code/)
  await tab.goto(url + '?example=0', { waitUntil: 'commit' })
  assert.equal(await preview.textContent(), programs[0])
  assert.ok(!requests.some(path => path.startsWith('/wasm/')))
  await tab.clock.install()
  await tab.goto(url, { waitUntil: 'commit' })
  assert.equal(await preview.textContent(), programs[fault])
  assert.ok(await preview.isVisible())
  editor.resolve()
  await tab.locator('.cm-content').waitFor()
  await tab.getByText('Loading checker and solvers…', { exact: true }).waitFor()
  assert.equal(await tab.locator('#output').textContent(), '')
  await tab.clock.fastForward(60001)
  await tab.getByText(/Loading the checker and solvers timed out/).waitFor()
  await tab.locator('#check').click()
  await tab.locator('.cm-content').press('End')
  await tab.keyboard.type(' ')
  assert.equal(await tab.locator('#status').innerText(), 'Edited')
  solver.resolve()
  await tab.locator('#status[data-standing=failed]').waitFor({ timeout: 65000 })
  assert.ok(!requests.includes('/examples.json') && !requests.includes('/wasm/verify.js'))
})

test('phone playground keeps the verdict and the selected code in view', async t => {
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  t.after(() => browser.close())
  const tab = await browser.newPage({ hasTouch: true, viewport: { width: 375, height: 667 } })
  await tab.goto('http://127.0.0.1:' + server.address().port + '/playground')
  await tab.locator('#fix').waitFor({ timeout: 65000 })
  const status = tab.locator('#status')
  const source = tab.locator('#source')
  for (const [width, height] of [[375, 667], [390, 844]]) {
    await tab.setViewportSize({ width, height })
    const box = await source.boundingBox()
    assert.ok(box.y < height * .4 && box.height >= height * .4 && box.y + box.height <= height)
    assert.ok((await status.boundingBox()).y < box.y)
    assert.ok(await tab.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
  }
  await tab.locator('#details').tap()
  await tab.locator('#show-code').tap()
  await tab.waitForFunction(() => {
    const mark = document.querySelector('.cm-target')
    if (!mark || mark.textContent !== '600') return false
    const box = mark.getBoundingClientRect()
    return box.top >= document.querySelector('.verdict').getBoundingClientRect().bottom &&
      box.bottom <= innerHeight && !document.activeElement.isContentEditable
  })
  await tab.locator('#fix').tap()
  await tab.locator('#status[data-standing=verified]').waitFor()
  await tab.locator('.more summary').tap()
  await tab.locator('#reset').tap()
  await tab.locator('#status[data-standing=failed]').waitFor()
  await tab.locator('#program').selectOption({ label: 'Absolute value' })
  assert.ok(await tab.locator('#guide').isVisible())
  await tab.setViewportSize({ width: 1280, height: 720 })
  await tab.locator('#reset').waitFor()
  await tab.locator('.result #status').waitFor()
  await tab.setViewportSize({ width: 375, height: 667 })
  await tab.goto('http://127.0.0.1:' + server.address().port + '/playground#src=' + encodeURIComponent(programs[0]))
  await tab.getByText('Review shared code before checking.').waitFor()
  assert.ok(await tab.locator('#guide').isVisible())
  assert.ok(await tab.locator('#details').isHidden())
  await tab.locator('#check').tap()
  await tab.locator('#status[data-standing=verified]').waitFor()
})

test('the checker reports standing once before strength and returns one complete receipt', async t => {
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  t.after(() => browser.close())
  const tab = await browser.newPage()
  await tab.goto('http://127.0.0.1:' + server.address().port + '/playground#src=fn')
  const run = source => tab.evaluate(async source => {
    const { check } = await import('/wasm/verify.js')
    const updates = []
    const receipt = await check(source, new AbortController().signal, standing => updates.push(standing))
    return { updates, receipt }
  }, source)
  const { updates, receipt } = await run(programs[0])
  assert.deepEqual(updates, ['verified'])
  assert.ok(receipt.definitions.some(d => d.strength?.tried > 0))
  assert.deepEqual(receipt, await check(programs[0], t.signal))
  // One file-wide notification even when two functions have mutants and
  // a failed example determines the standing before mutation starts.
  const mixed = programs[0] + '\n' + programs[0].replaceAll('successor', 'nextValue').replace('== 5', '== 6')
  const failed = await run(mixed)
  assert.equal(failed.receipt.standing, 'failed')
  assert.deepEqual(failed.updates, [failed.receipt.standing])
  assert.deepEqual(failed.receipt.definitions.filter(d => d.strength?.tried).map(d => d.name),
    ['successor', 'nextValue'])
  assert.deepEqual((await run('fn')).updates, [])
  assert.deepEqual((await run('fn one() -> i64 { 1 }')).updates, [])

  const recursive = programs.findIndex(source => source.includes('spec fn first_true'))
  assert.ok(recursive >= 0)
  await tab.setViewportSize({ width: 375, height: 667 })
  await tab.goto('http://127.0.0.1:' + server.address().port + '/playground?example=' + recursive)
  const stop = tab.getByRole('button', { name: 'Stop', exact: true })
  await stop.waitFor({ timeout: 10000 })
  await tab.locator('#details').click()
  assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight))
  assert.match(await tab.locator('#status').innerText(), /Verified.*strength/s)
  assert.equal(await tab.locator('#proof').isVisible(), false)
  await tab.getByRole('button', { name: /Continue/ }).click()
  assert.match(await tab.locator('#status').innerText(), /5 minutes/)
  await stop.click()
  await tab.getByText(/strength check stopped/).waitFor()
  assert.ok(await tab.locator('#details').isHidden())
  await tab.setViewportSize({ width: 1280, height: 720 })
  assert.match(await tab.locator('#status').innerText(), /Verified/)
  assert.equal(await tab.locator('#output').textContent(), '')

  // Keep the real host, deadline and editor. Control only the compiler messages.
  await tab.clock.install()
  const simulate = async messages => {
    await tab.route('**/wasm/checker.js', async route => route.fulfill({
      response: await route.fetch(),
      body: `self.onmessage = ({ data }) => {
        if (!data.pipe) return postMessage({ declarations: {} })
        postMessage({ standing: 'verified' })
        for (const message of ${JSON.stringify(messages)}) postMessage(message)
      }`,
    }), { times: 1 })
    await tab.locator('#check').click()
  }
  await simulate([])
  await stop.waitFor()
  await tab.clock.fastForward(60000)
  await tab.getByText(/Verified.*strength check timed out/).waitFor()
  await simulate([])
  await stop.waitFor()
  await tab.clock.fastForward(6000)
  await tab.getByRole('button', { name: /Continue/ }).click()
  await tab.clock.fastForward(60000)
  assert.equal(await stop.isVisible(), true)
  await tab.clock.fastForward(235000)
  await tab.getByText(/Verified.*strength check timed out/).waitFor({ timeout: 3000 })
  await simulate([{ error: 'Worker failed.' }])
  await tab.getByText(/Verified.*strength check unavailable/).waitFor()
  await simulate([{ receipt: { standing: 'failed' } }])
  await tab.getByText(/Check unavailable.*Inconsistent/).waitFor()
  await simulate([{ standing: 'verified' }])
  await tab.getByText(/Check unavailable.*Invalid verification standing/).waitFor()
  await simulate([{ receipt: { standing: 'verified' } }])
  await tab.getByText(/Check unavailable.*Invalid receipt/).waitFor({ timeout: 3000 })
  await simulate([])
  await stop.waitFor()
  await tab.locator('.cm-content').fill('fn')
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'rejected')
  assert.equal(await stop.isVisible(), false)
  await tab.clock.fastForward(300000)
  assert.equal(await tab.locator('#status').innerText(), 'Does not compile')
  assert.equal(JSON.parse(await tab.locator('#output').textContent()).standing, null)
})

test('browser checks preserve native evidence without submitting the source', async t => {
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const origin = 'http://127.0.0.1:' + server.address().port
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  t.after(() => browser.close())
  const tab = await browser.newPage()
  tab.setDefaultTimeout(65000)
  const posts = []
  tab.on('request', request => {
    if (request.method() !== 'GET') posts.push(request.url())
  })
  await tab.goto(origin + '/playground#src=' + encodeURIComponent(programs[0]))
  await tab.getByText('Review shared code before checking.').waitFor()
  assert.equal(await tab.evaluate(() => performance.getEntriesByType('resource')
    .some(entry => entry.name.includes('/wasm/'))), false)
  const picker = tab.getByRole('combobox', { name: 'Choose a program' })
  await picker.selectOption('new')
  const starter = tab.locator('.cm-content', { hasText: 'Your first Accord program.' })
  await starter.waitFor()
  assert.equal(new URL(tab.url()).hash, '')
  assert.equal(new URL(tab.url()).searchParams.get('example'), 'new')
  await tab.locator('.cm-content').fill('fn draft() -> Bool { true }')
  await picker.selectOption('shared')
  await tab.getByText('Review shared code before checking.').waitFor()
  assert.equal(await tab.locator('#output').textContent(), '')
  await picker.selectOption('new')
  assert.match(await tab.locator('.cm-content').innerText(), /fn draft/)
  await tab.locator('#reset').click()
  await starter.waitFor()
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'verified')
  for (const [id, title] of lessons) {
    if (id === fault || id === 0) continue
    await picker.selectOption({ label: title })
    await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'verified')
    assert.deepEqual(JSON.parse(await tab.locator('#output').textContent()), await check(programs[id], t.signal), title)
  }
  await tab.goto(origin + '/playground')
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'failed')
  assert.equal(await picker.inputValue(), String(fault))
  assert.equal(await tab.locator('#status').innerText(), '9 examples passed\n1 contract failed')
  assert.deepEqual(await tab.locator('#explanation dd').allTextContents(), ['""', 'true', '600'])
  const inspectRetry = async () => {
    await tab.locator('.cm-content').press('ControlOrMeta+Home')
    // ArrowDown moves by visual rows, which depend on the editor width.
    await tab.locator('.cm-line').filter({ hasText: /^pub fn retryable_error/ })
      .click({ position: { x: 8, y: 10 } })
    await tab.keyboard.press('Home')
    for (let i = 0; i < 9; i++) await tab.keyboard.press('ArrowRight')
    await tab.keyboard.press('F1')
    const text = await tab.locator('.word-help').innerText({ timeout: 10000 })
    await tab.keyboard.press('Escape')
    assert.match(text, /retryable_error/)
    return text
  }
  assert.match(await inspectRetry(), /Postcondition refuted[\s\S]*status = 600/)
  await tab.locator('#show-code').click()
  assert.equal(await tab.evaluate(() => getSelection().toString()), '600')
  await tab.locator('#fix').click()
  assert.equal(await tab.evaluate(() => getSelection().toString()), '599')
  assert.doesNotMatch(await inspectRetry(), /refuted|status = 600/)
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'verified')
  assert.deepEqual(JSON.parse(await tab.locator('#output').textContent()), await check(programs[fixed], t.signal))
  await tab.setViewportSize({ width: 390, height: 844 })
  await tab.goto(origin + '/playground?example=' + fault)
  await tab.locator('#fix').waitFor()
  assert.ok(await tab.evaluate(() => document.documentElement.scrollWidth <= innerWidth &&
    document.querySelector('#status').getBoundingClientRect().bottom <= innerHeight))
  await tab.locator('.cm-content').press('ControlOrMeta+Home')
  await tab.keyboard.insertText('// Keep my edit\n')
  await tab.locator('#fix').click()
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'verified')
  assert.deepEqual(JSON.parse(await tab.locator('#output').textContent()), await check('// Keep my edit\n' + programs[fixed], t.signal))
  await tab.setViewportSize({ width: 1280, height: 720 })
  const custom = [
    'fn eligible(age: i32) -> Bool',
    '    intent "Limit eligibility by age."',
    '    ensures result implies age >= 18',
    '{',
    '    age >= 9',
    '}',
  ].join('\n')
  await picker.selectOption('new')
  await tab.locator('.cm-content').fill(custom)
  await tab.locator('#fix').waitFor()
  assert.equal(await tab.locator('#repair ins').innerText(), '+ age >= 18')
  await tab.locator('#fix').click()
  assert.equal(await tab.evaluate(() => getSelection().toString()), '18')
  // Fixing the implementation still leaves a one-way contract open.
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'incomplete')
  assert.match(await tab.locator('#explanation').innerText(), /contract allows both .* and .* for the same input/)
  assert.equal(await tab.locator('#fix').isVisible(), false)
  assert.deepEqual(JSON.parse(await tab.locator('#output').textContent()), await check(custom.replace('>= 9', '>= 18'), t.signal))
  for (const [source, expected] of [
    [programs[0], 'verified'],
    [programs[0].replace('    requires n < 100\n', ''), 'failed'],
    [programs[fault], 'failed'],
    [read('../conformance/cases/recursion.accord'), 'verified'],
    [read('../conformance/cases/recursion-tail.accord'), 'verified'],
    [read('../conformance/cases/provider-retry.accord'), 'verified'],
    [read('../conformance/cases/provider-retry-ignore-cancel-fault.accord'), 'failed'],
    [read('../conformance/cases/machine-unhelped.accord'), 'incomplete'],
    ['fn', 'rejected'],
  ]) {
    const receipt = await tab.evaluate(async source => {
      const { verify } = await import('/verification.js')
      return verify(source, new AbortController().signal)
    }, source)
    assert.equal(receipt.standing ?? receipt.status, expected)
    assert.deepEqual(receipt, await check(source, t.signal))
  }
  // A browser failure must never silently retry the source against /check.
  await assert.rejects(tab.evaluate(async source => {
    const { verify } = await import('/verification.js')
    const controller = new AbortController()
    const result = verify(source, controller.signal)
    setTimeout(() => controller.abort(), 10)
    return result
  }, programs[fixed]), /abort/i)
  // A blocked cvc5 must not prevent the editor from cancelling the check.
  await tab.route('**/wasm/cvc5.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: `export default function runCvc5() {
      console.log('cvc5 entered ' + globalThis.constructor.name)
      const end = performance.now() + 30000
      while (performance.now() < end) {}
    }`,
  }))
  const entered = tab.waitForEvent('console', message => message.text().startsWith('cvc5 entered'))
  await tab.goto(origin + '/playground')
  assert.equal((await entered).text(), 'cvc5 entered DedicatedWorkerGlobalScope')
  const blocked = tab.workers().find(w => w.url().endsWith('/cvc5-worker.js'))
  assert.ok(blocked)
  const stopped = blocked.waitForEvent('close', { timeout: 5000 })
  await tab.locator('.cm-content').press('ControlOrMeta+a')
  await tab.keyboard.insertText('fn')
  await stopped
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'rejected',
    undefined, { timeout: 5000 })
  await tab.route('**/wasm/cvc5.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: "export default function runCvc5({ print }) { print('unknown') }",
  }))
  // Use a valid program so an actual refutation cannot mask the unknown.
  await tab.goto(origin + '/playground?example=0')
  await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'incomplete')
  await tab.route('**/wasm/cvc5.gz', route => route.abort())
  await tab.goto(origin + '/playground')
  await tab.getByText(/Check unavailable/).first().waitFor()
  assert.equal(await tab.locator('#output').textContent(), '')
  assert.deepEqual(posts, [])
  assert.equal((await fetch(origin + '/check', { method: 'POST' })).status, 404)
})
