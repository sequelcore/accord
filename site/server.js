import { createServer } from 'node:http'
import { randomBytes } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { buildSync, stop } from 'esbuild'
import { check } from './check.js'
import { index, page, programs, read, keywords } from './docs.js'

const bundle = buildSync({
  absWorkingDir: import.meta.dirname, entryPoints: ['editor.js'], bundle: true, write: false,
  format: 'esm', minify: true, metafile: true, define: { ACCORD_KEYWORDS: JSON.stringify(keywords) },
})
const editor = bundle.outputFiles[0].contents
export const editorInputs = Object.keys(bundle.metafile.inputs)
// Release the build worker so a running site doesn't lock esbuild on Windows.
await stop()

export const assets = new Map([
  ...['geist', 'geist-mono'].map(name => {
    const file = `./node_modules/@fontsource-variable/${name}/files/${name}-latin-wght-normal.woff2`
    return ['/' + name + '.woff2', ['font/woff2', readFileSync(new URL(file, import.meta.url))]]
  }),
  ['/knot.js', ['text/javascript', read('knot.js')]],
  ['/theme.js', ['text/javascript', read('theme.js')]],
  ['/lesson.js', ['text/javascript', read('lesson.js')]],
  ['/verification.js', ['text/javascript', read('verification.js')]],
  ['/accord.svg', ['image/svg+xml', read('accord.svg')]],
  ['/github.svg', ['image/svg+xml', read('github.svg')]],
  ['/social-card.png', ['image/png', readFileSync(new URL('social-card.png', import.meta.url))]],
  ['/style.css', ['text/css', read('style.css')]],
  ['/editor.js', ['text/javascript', editor]],
  ['/app.js', ['text/javascript', read('app.js')]],
  ['/playground.js', ['text/javascript', read('playground.js')]],
  ['/search.json', ['application/json', JSON.stringify(index)]],
  ['/examples.json', ['application/json', JSON.stringify(programs)]],
])

export function browserAssets() {
  const files = new Map()
  for (const [name, path] of Object.entries({
    'accord.wasm': '../target/wasm32-unknown-unknown/release/accord.wasm',
    'cvc5.js': '../target/playground/cvc5.js',
    'cvc5.gz': '../target/playground/cvc5.gz',
    'z3.gz': '../target/playground/z3.gz',
    'z3-built.js': 'wasm/node_modules/z3-solver/build/z3-built.js',
    'checker.js': 'wasm/checker.js',
    'cvc5-worker.js': 'wasm/cvc5-worker.js',
    'z3.js': 'wasm/z3.js',
    'verify.js': 'wasm/verify.js',
  })) {
    const type = name.endsWith('.js') ? 'text/javascript'
      : name.endsWith('.wasm') ? 'application/wasm' : 'application/gzip'
    files.set('/wasm/' + name, [type, readFileSync(new URL(path, import.meta.url))])
  }
  return files
}

export function policy(browser, style) {
  const scripts = browser ? "script-src 'self' 'wasm-unsafe-eval'; " : ''
  // CodeMirror uses inline geometry and embedded SVG lint markers.
  return scripts + `default-src 'self'; style-src 'self' '${style}'; style-src-attr 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'`
}

export function docsServer({ browser = false } = {}) {
  const wasm = browser ? browserAssets() : new Map()
  let busy = false
  return createServer(async (req, res) => {
    const host = '127.0.0.1:' + res.socket.localPort
    const nonce = randomBytes(18).toString('base64')
    const send = (status, type, data) => {
      if (browser) {
        res.setHeader('Cross-Origin-Opener-Policy', 'same-origin')
        res.setHeader('Cross-Origin-Embedder-Policy', 'require-corp')
      }
      res.writeHead(status, { 'Content-Type': type.startsWith('text/') ? type + '; charset=utf-8' : type, 'Cache-Control': 'no-store',
        'Content-Security-Policy': policy(browser, 'nonce-' + nonce) })
      res.end(data)
    }
    const error = (code, message) => send(code, 'text/plain', message)
    if (req.headers.host !== host) return error(403, 'Open http://' + host)
    const path = req.url.split('?')[0]
    if (req.method === 'GET') {
      if (wasm.has(path)) return send(200, ...wasm.get(path))
      if (assets.has(path)) return send(200, ...assets.get(path))
      const html = page(path, browser)
      if (html) return send(200, 'text/html', html.replace('{{nonce}}', nonce))
    }
    if (browser || req.method !== 'POST' || path !== '/check') return error(404, 'Page not found')
    if (req.headers.origin !== 'http://' + host || req.headers['content-type'] !== 'text/plain') {
      return error(403, 'Open the playground locally.')
    }
    if (busy) return error(429, 'Another check is running. Try again shortly.')
    const size = Number(req.headers['content-length'])
    if (!Number.isInteger(size)) return error(411, 'Content-Length required.')
    if (!size || size > 16384) return error(413, 'Enter a program up to 16 KiB.')
    const disconnect = new AbortController()
    res.once('close', () => disconnect.abort())
    busy = true
    try {
      let source = ''
      for await (const chunk of req.setEncoding('utf8')) source += chunk
      const result = await check(source, disconnect.signal)
      send(200, 'application/json', JSON.stringify(result))
    } catch (cause) {
      if (disconnect.signal.aborted) return
      if (cause.name === 'TimeoutError') return error(504, 'Check timed out after 60 seconds.')
      console.error('Playground check interrupted', cause)
      error(500, 'Check interrupted. Try again.')
    } finally {
      busy = false
    }
  })
}

if (import.meta.main) {
  const browser = process.argv.includes('--wasm')
  const port = browser ? 4174 : 4173
  docsServer({ browser }).listen(port, '127.0.0.1',
    () => console.log(`Accord docs at http://127.0.0.1:${port}`))
}
