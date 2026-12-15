import { createHash } from 'node:crypto'
import { once } from 'node:events'
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { chromium } from 'playwright-core'
import { assets, browserAssets, docsServer, editorInputs, policy } from '../server.js'
import { page, read, routes } from '../docs.js'
import { notices, solverFiles } from './distribution.js'

// Hash the stylesheet emitted by this bundle. A per-request nonce would
// become a reusable constant in a static file.
async function editorStyle() {
  const browser = await chromium.launch({ executablePath: process.env.ACCORD_BROWSER })
  const server = docsServer({ browser: true }).listen(0, '127.0.0.1')
  try {
    await once(server, 'listening')
    const tab = await browser.newPage()
    await tab.goto('http://127.0.0.1:' + server.address().port + '/playground#src=fn')
    await tab.locator('.cm-editor').waitFor()
    const style = tab.locator('head style')
    const css = await style.textContent()
    await tab.locator('#check').click()
    await tab.waitForFunction(() => document.querySelector('#status').dataset.standing === 'rejected')
    if (!css || css !== await style.textContent()) throw new Error('Editor styles changed after diagnostics')
    return 'sha256-' + createHash('sha256').update(css).digest('base64')
  } finally {
    server.close()
    await browser.close()
  }
}

const headers = `/*
  Cross-Origin-Opener-Policy: same-origin
  Cross-Origin-Embedder-Policy: require-corp
  Content-Security-Policy: ${policy(true, await editorStyle())}
  Cache-Control: no-cache
`
// Use a fresh directory so an old bundle, source archive or uncompressed
// solver can never be published by a subsequent export.
const directory = mkdtempSync(join(import.meta.dirname, '../../target/accord-site-'))
function write(path, data) {
  if (Buffer.byteLength(data) > 25 * 1024 ** 2) throw new Error('Static asset too large: ' + path)
  const file = join(directory, path)
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, data, { flag: 'wx' })
}
const browser = browserAssets()
const solver = solverFiles(browser)
const { text, rust } = notices(editorInputs)
write('licenses/notices.txt', text)
write('licenses/rust.html', rust)
for (const [name, data] of solver) write('licenses/' + name, data)
write('licenses.html', read('wasm/licenses.html'))
for (const [path, [, data]] of [...assets, ...browser]) write(path, data)
for (const route of ['/', '/playground', ...routes]) {
  const html = page(route, true).replace(' nonce="{{nonce}}"', '')
    .replace('</main>', '<footer class="licenses"><a href="/licenses">Licenses and solver source</a></footer></main>')
  if (html.includes('{{nonce}}')) throw new Error('Unresolved nonce in ' + route)
  write(route === '/' ? 'index.html' : route + '.html', html)
}
write('_headers', headers)
console.log(directory)
