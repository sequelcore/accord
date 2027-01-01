import { existsSync } from 'node:fs'
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { test } from 'node:test'
import { challenges, faultId, fixedId, index, keywords, lessons, origin, page, programs, read, repositoryLinks, routes, starterId } from './docs.js'
import { docsServer } from './server.js'
import { describe, diagnosticText } from './verification.js'
import { check } from './check.js'
import { glossary } from './help.js'

test('the editor offers reserved words and built-ins without diagnostic labels', () => {
  for (const word of ['length', 'slice', 'requires', 'import']) assert.ok(keywords.includes(word), word)
  assert.ok(!keywords.includes('keyword'))
  assert.ok(!keywords.includes('built-in function'))
})

test('cursor help links to real sections of the language reference', () => {
  for (const [word, [reference, explanation]] of glossary) {
    const [route, id] = reference.split('#')
    assert.ok(page(route)?.includes(`id="${id}"`), word)
    assert.ok(explanation.length, word)
  }
})

test('the landing page leads from the introduction to real programs without an editor', () => {
  const html = page('/')
  assert.match(html, /class="intro"[\s\S]*class="studies"/)
  assert.doesNotMatch(html, /id="source"|id="check"|id="fix"/)
  assert.equal(html.match(/<h1>/g).length, 1)
})

test('only the playground embeds program sources as inert JSON', () => {
  const block = /<script id="examples" type="application\/json">([^<]+)<\/script>/
  assert.deepEqual(JSON.parse(page('/playground').match(block)[1]), programs)
  assert.doesNotMatch(page('/'), block)
  assert.doesNotMatch(page('/learn'), block)
})

test('every page has its own title, description and link preview', async t => {
  const meta = (html, key) => html.match(new RegExp(`(?:name|property)="${key}" content="([^"]*)"`))?.[1]
  const seen = new Set()
  for (const route of ['/', '/playground', ...routes]) {
    const html = page(route)
    const title = html.match(/<title>([^<]+)<\/title>/)[1]
    const description = meta(html, 'description')
    assert.ok(description && description.length <= 160, route)
    assert.ok(!seen.has(title) && !seen.has(description), route)
    seen.add(title).add(description)
    assert.equal(meta(html, 'og:title'), title, route)
    assert.equal(meta(html, 'og:description'), description, route)
    assert.equal(meta(html, 'og:url'), origin + route, route)
    assert.ok(html.includes(`<link rel="canonical" href="${origin + route}">`), route)
    assert.equal(meta(html, 'og:image'), origin + '/social-card.png', route)
  }
  const server = docsServer().listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const card = await fetch(`http://127.0.0.1:${server.address().port}/social-card.png`)
  assert.equal(card.headers.get('content-type'), 'image/png')
  const png = Buffer.from(await card.arrayBuffer())
  assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [1200, 630])
})

test('the README knot stays out of the article and the introduction keeps its anchor', () => {
  assert.match(read('../README.md'), /^<img src="site\/accord\.svg"[^>]*>\s+# Accord\s/)
  const html = page('/docs')
  assert.doesNotMatch(html, /src="site\/accord\.svg"/)
  assert.ok(html.includes('<h1 id="accord">Accord</h1>'))
  assert.ok(index.some(entry => entry.href === '/docs#accord'))
})

test('highlighted examples preserve the source sent to the playground', () => {
  const article = page('/docs').split('<article>')[1]
  const code = article.match(/<code class="language-accord">([\s\S]*?)<\/code>/)[1]
  assert.match(code, /<span class="tok-keyword">requires<\/span>/)
  assert.ok(code.includes('&lt;'))
  const source = code.replace(/<\/?span[^>]*>/g, '')
    .replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&')
  assert.equal(source, programs[0])
})

test('documentation links to repository files name files that exist', () => {
  assert.ok(repositoryLinks.length)
  for (const [page, dest] of repositoryLinks) {
    assert.ok(existsSync(new URL('../' + dest.replace(/\/$/, ''), import.meta.url)), page + ' links to ' + dest)
  }
})

test('search and documentation links resolve to rendered headings', () => {
  assert.ok(index.some(entry => entry.href === '/contracts#decision-tables'))
  assert.ok(index.some(entry => entry.href === '/llm#contracts'))
  const routes = new Set(index.map(entry => entry.href.split('#')[0]))
  for (const route of routes) {
    const html = page(route)
    for (const [, href] of html.matchAll(/href="([^"]+)"/g)) {
      if (href.startsWith('http') || href === '/style.css' || href === '/accord.svg') continue
      const url = new URL(href, 'http://localhost' + route)
      const target = page(url.pathname)
      assert.ok(target, route + ' links to ' + href)
      if (url.hash) assert.ok(target.includes('id="' + url.hash.slice(1) + '"'), href)
      if (url.searchParams.has('example')) assert.ok(programs[url.searchParams.get('example')])
    }
  }
  for (const { href } of index) {
    const [route, id] = href.split('#')
    assert.ok(page(route).includes('id="' + id + '"'), href)
  }
})

test('every guided program checks as described', async t => {
  assert.equal(new Set(lessons.map(([id]) => id)).size, 6)
  for (const [id, title] of lessons) {
    const receipt = await check(programs[id], t.signal)
    assert.equal(receipt.standing, id === faultId ? 'failed' : 'verified', title)
    const examples = receipt.definitions.flatMap(def => def.examples ?? [])
    assert.ok(examples.length && examples.every(item => item.run === 'passed'), title)
  }
})

test('the starter verifies and each challenge fails until its intended fix', async t => {
  const starter = await check(programs[starterId], t.signal)
  assert.equal(starter.standing, 'verified')
  const overflow = await check(programs[starterId].replace(/^ {4}requires .*\n/m, ''), t.signal)
  assert.match(describe(overflow).title, /^Overflow on line/)
  const fixes = [
    source => source.replace('else { n }', 'else if n < 0 { 0 } else { n }'),
    source => source.replace(/( {4}\| total >= 25 => 4\n)( {4}\| total >= 75 => 0\n)/, '$2$1'),
    source => source.replace(/\{\n {4}n\n\}/, '{\n    if n < 0 { -n } else { n }\n}')
      .replace('    ensures result >= 0', '    requires n > -2147483648\n    ensures result >= 0'),
  ]
  assert.equal(challenges.length, fixes.length)
  for (const [[id, title], fix] of challenges.map((c, i) => [c, fixes[i]])) {
    assert.equal((await check(programs[id], t.signal)).standing, 'failed', title)
    const solved = fix(programs[id])
    assert.notEqual(solved, programs[id], title)
    assert.equal((await check(solved, t.signal)).standing, 'verified', title)
  }
  // Fixing only the body of the absolute value still overflows.
  const [absolute] = challenges.at(-1)
  const partial = programs[absolute].replace(/\{\n {4}n\n\}/, '{\n    if n < 0 { -n } else { n }\n}')
  assert.match(describe(await check(partial, t.signal)).title, /^Overflow on line/)
})

test('proof details name an unverified callee in words', async t => {
  const receipt = await check(programs[faultId], t.signal)
  const unverified = receipt.diagnostics.find(d => d.code === 'ACC0014')
  assert.deepEqual(diagnosticText(unverified, receipt),
    { label: 'not proved', message: 'It calls retryable_error, which is not verified.' })
})

test('guidance distinguishes incomplete proofs, failures and traces', async t => {
  const incomplete = await check(read('../conformance/cases/machine-unhelped.accord'), t.signal)
  const pending = describe(incomplete)
  assert.equal(pending.title, 'Incomplete')
  assert.match(pending.text, /not shown to be reachable/)
  assert.equal(pending.bound, undefined)
  const machine = read('examples/bank-transfer.accord').replace('receiver + 10', 'receiver + 11')
  const broken = describe(await check(machine, t.signal))
  assert.equal(broken.title, 'Check failed')
  assert.match(broken.text, /invariant/)
  assert.deepEqual(broken.trace.map(step => step.call), ['start()', 'send_ten()'])
})

test('the local playground checks edits and rejects cross-origin or oversized submissions', async t => {
  const server = docsServer().listen(0, '127.0.0.1')
  t.after(() => server.close())
  await once(server, 'listening')
  const origin = 'http://127.0.0.1:' + server.address().port
  for (const path of ['/accord.svg', '/github.svg']) {
    const icon = await fetch(origin + path)
    assert.equal(icon.status, 200)
    assert.match(icon.headers.get('content-type'), /^image\/svg\+xml/)
  }
  for (const path of ['/geist.woff2', '/geist-mono.woff2', '/theme.js', '/knot.js', '/lesson.js', '/verification.js']) {
    const asset = await fetch(origin + path)
    assert.equal(asset.status, 200, path)
    assert.ok((await asset.arrayBuffer()).byteLength > 0)
  }
  const submit = (body, from = origin) => fetch(origin + '/check', {
    method: 'POST', headers: { Origin: from, 'Content-Type': 'text/plain' }, body,
  })
  assert.equal((await submit(programs[0], 'https://example.org')).status, 403)
  assert.equal((await submit('x'.repeat(16385))).status, 413)
  const valid = await (await submit(programs[0])).json()
  assert.equal(valid.standing, 'verified')
  assert.match(describe(valid).text, /2 obligations proved/)
  const repeated = await (await submit(programs[0])).json()
  assert.deepEqual(repeated.definitions[0].obligations.map(o => o.reused), [false, false])
  assert.deepEqual(repeated, valid)
  const broken = await (await submit(programs[0].replace('    requires n < 100\n', ''))).json()
  assert.equal(broken.standing, 'failed')
  assert.equal(broken.definitions[0].obligations[1].counterexample[0].source, '2147483647')
  assert.equal(describe(broken).title, 'Overflow on line 4')
  assert.equal(describe(broken).line, 4)
  assert.equal(broken.definitions[0].examples[0].run, 'passed')
  const fault = programs[faultId]
  const fixed = programs[fixedId]
  assert.equal(fault.replace('status <= 600', 'status <= 599'), fixed)
  const failure = await (await submit(fault)).json()
  assert.equal(failure.standing, 'failed')
  const result = describe(failure, fault)
  assert.equal(result.title, '9 examples passed\n1 contract failed')
  assert.match(result.text, /status is at most 600.*599/)
  assert.deepEqual(result.inputs.map(i => i.source), ['""', 'true', '600'])
  assert.equal(result.line, 17)
  assert.equal(result.bound.line, 20)
  assert.equal(fault.split('\n')[19].slice(result.bound.column, result.bound.column + 3), '600')
  const edited = fault.replace('status <= 600', 'status <= 601')
  const other = describe(await (await submit(edited)).json(), edited)
  assert.equal(other.title, result.title)
  assert.equal(other.bound.old, '601')
  assert.equal(other.bound.replacement, '599')
  const different = fault.replace('status <= 600', 'status < 601')
  const ambiguous = describe(await (await submit(different)).json(), different)
  assert.equal(ambiguous.bound, undefined)
  assert.match(ambiguous.clause, /^ensures/)
  // Rewriting the literal would break the other guarantee about n.
  const guarded = 'fn above(n: i32) -> Bool\n    ensures result implies n > 10\n' +
    '    ensures n > 5 implies result\n{\n    n > 5\n}\n'
  const conflict = describe(await (await submit(guarded)).json(), guarded)
  assert.equal(conflict.title, '1 contract failed')
  assert.equal(conflict.bound, undefined)
  // The comparison is on k + n, not on n.
  const sum = 'fn above(k: i32, n: i32) -> Bool\n    requires k > 0 and k < 10 and n > 0 and n < 10\n' +
    '    ensures result implies k + n > 10\n{\n    k + n > 5\n}\n'
  const shifted = describe(await (await submit(sum)).json(), sum)
  assert.equal(shifted.title, '1 contract failed')
  assert.equal(shifted.bound, undefined)
  const success = await (await submit(fixed)).json()
  assert.equal(success.standing, 'verified')
  const verified = describe(success, fixed)
  assert.equal(verified.title, 'Verified')
  assert.equal(verified.text, '9 examples passed · 6 obligations proved')
  const rejected = await (await submit('fn')).json()
  assert.equal(rejected.status, 'rejected')
  assert.equal(describe(rejected).title, 'Does not compile')
  assert.equal(rejected.diagnostics[0].line, 1)
  assert.equal(rejected.file, 'play.accord')
  const sampled = await (await submit('fn zero() -> i32 { 0 }\nexample zero() == 0')).json()
  assert.equal(sampled.standing, 'no_postcondition')
  assert.equal(describe(sampled).title, 'Checked without a postcondition')
  const unverified = await (await submit('fn zero() -> i32 { 0 }')).json()
  assert.equal(unverified.standing, 'unverified')
  const incomplete = await (await submit('fn positive(n: i32) -> Bool ensures n > 0 implies result { n > 0 }')).json()
  assert.equal(incomplete.standing, 'incomplete')
  const controller = new AbortController()
  controller.abort()
  await assert.rejects(check(programs[0], controller.signal), { name: 'AbortError' })
})
