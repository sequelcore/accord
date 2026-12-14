import { createServer } from 'node:http'
import { randomBytes } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { buildSync, stop } from 'esbuild'
import { check } from './check.js'
import { index, page, programs, read, keywords } from './docs.js'

const editor = buildSync({
  absWorkingDir: import.meta.dirname, entryPoints: ['editor.js'], bundle: true, write: false,
  format: 'esm', minify: true, define: { ACCORD_KEYWORDS: JSON.stringify(keywords) },
}).outputFiles[0].contents
// Release the build worker so a running site doesn't lock esbuild on Windows.
await stop()

const assets = new Map([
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
  ['/style.css', ['text/css', read('style.css')]],
  ['/editor.js', ['text/javascript', editor]],
  ['/app.js', ['text/javascript', read('app.js')]],
  ['/playground.js', ['text/javascript', read('playground.js')]],
  ['/search.json', ['application/json', JSON.stringify(index)]],
  ['/examples.json', ['application/json', JSON.stringify(programs)]],
])

export function docsServer() {
  let busy = false
  return createServer(async (req, res) => {
    const host = '127.0.0.1:' + res.socket.localPort
    const nonce = randomBytes(18).toString('base64')
    const send = (status, type, data) => {
      res.writeHead(status, { 'Content-Type': type.startsWith('font/') ? type : type + '; charset=utf-8', 'Cache-Control': 'no-store',
        // CodeMirror uses inline geometry and embedded SVG lint markers.
        'Content-Security-Policy': `default-src 'self'; style-src 'self' 'nonce-${nonce}'; style-src-attr 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'` })
      res.end(data)
    }
    const error = (code, message) => send(code, 'text/plain', message)
    if (req.headers.host !== host) return error(403, 'Open http://' + host)
    const path = req.url.split('?')[0]
    if (req.method === 'GET') {
      if (assets.has(path)) return send(200, ...assets.get(path))
      const html = page(path)
      if (html) return send(200, 'text/html', html.replace('{{nonce}}', nonce))
    }
    if (req.method !== 'POST' || path !== '/check') return error(404, 'Page not found')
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
  docsServer().listen(4173, '127.0.0.1', () => console.log('Accord docs at http://127.0.0.1:4173'))
}
