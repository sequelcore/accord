import assert from 'node:assert/strict'
import { once } from 'node:events'
import { test } from 'node:test'
import { index, page, programs, read } from './docs.js'
import { docsServer } from './server.js'
import { describe, retryResult } from './verification.js'
import { check } from './check.js'

test('the landing page leads from the introduction to real programs without an editor', () => {
  const html = page('/')
  assert.match(html, /class="intro"[\s\S]*class="studies"/)
  assert.doesNotMatch(html, /id="source"|id="check"|id="fix"/)
  assert.equal(html.match(/<h1>/g).length, 1)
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

test('search and documentation links resolve to rendered headings', () => {
  assert.ok(index.some(entry => entry.href === '/syntax#decision-tables'))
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
  const broken = await (await submit(programs[0].replace('    requires n < 100\n', ''))).json()
  assert.equal(broken.standing, 'failed')
  assert.equal(broken.definitions[0].obligations[1].counterexample[0].source, '2147483647')
  assert.equal(describe(broken).title, 'Overflow on line 4')
  assert.equal(describe(broken).line, 4)
  assert.equal(broken.definitions[0].examples[0].run, 'passed')
  const [, faultId, fixedId] = page('/playground').match(/example=(\d+)" data-fixed="(\d+)"/)
  const fault = programs[faultId]
  const fixed = programs[fixedId]
  assert.equal(fault.replace('status <= 600', 'status <= 599'), fixed)
  const failure = await (await submit(fault)).json()
  assert.equal(failure.standing, 'failed')
  assert.deepEqual(retryResult(failure), { title: '9 examples passed\n1 contract refuted', text: 'status = 600' })
  const success = await (await submit(fixed)).json()
  assert.equal(success.standing, 'verified')
  assert.deepEqual(retryResult(success), { title: '9 examples passed\n6 obligations proved', text: '' })
  const rejected = await (await submit('fn')).json()
  assert.equal(rejected.status, 'rejected')
  assert.equal(describe(rejected).title, 'Does not compile')
  assert.equal(rejected.diagnostics[0].line, 1)
  assert.equal(rejected.file, 'play.accord')
  const unverified = await (await submit('fn zero() -> i32 { 0 }')).json()
  assert.equal(unverified.standing, 'unverified')
  const incomplete = await (await submit('fn positive(n: i32) -> Bool ensures n > 0 implies result { n > 0 }')).json()
  assert.equal(incomplete.standing, 'incomplete')
  const controller = new AbortController()
  controller.abort()
  await assert.rejects(check(programs[0], controller.signal), { name: 'AbortError' })
})
