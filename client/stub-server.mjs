// A loopback host for the client that keeps its results in memory. Tests
// decide when and how each job ends through `onPost`.
// Usage: node client/stub-server.mjs [port]
import { once } from 'node:events'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { buildStateModule } from './build.mjs'

const MAX_BODY = 64 * 1024 * 1024
/** The most rows a list holds: the `History` machine's bound. */
const MAX_ROWS = 50

const HEADERS = {
  'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  'X-Content-Type-Options': 'nosniff',
  'Cross-Origin-Resource-Policy': 'same-origin',
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Vary': 'Origin, Sec-Fetch-Site, Sec-Fetch-Mode, Sec-Fetch-Dest',
  'Cache-Control': 'no-store',
}

/** A request refused, with the status and reason it is answered with. */
class Refusal extends Error {
  constructor(status, reason, headers = {}) {
    super(reason)
    this.status = status
    this.headers = headers
  }
}

/** The length of the well-formed UTF-8 sequence at `i`, or 0 (Unicode's table
 * 3-7). */
function sequence(bytes, i) {
  const lead = bytes[i]
  if (lead < 0x80) return 1
  const size = lead >= 0xc2 && lead <= 0xdf ? 2 : lead >= 0xe0 && lead <= 0xef ? 3 : lead >= 0xf0 && lead <= 0xf4 ? 4 : 0
  if (size === 0 || i + size > bytes.length) return 0
  const low = lead === 0xe0 ? 0xa0 : lead === 0xf0 ? 0x90 : 0x80
  const high = lead === 0xed ? 0x9f : lead === 0xf4 ? 0x8f : 0xbf
  if (bytes[i + 1] < low || bytes[i + 1] > high) return 0
  for (let k = 2; k < size; k++) if ((bytes[i + k] & 0xc0) !== 0x80) return 0
  return size
}

function isSpace(bytes, i, size) {
  const [a, b, c] = [bytes[i], bytes[i + 1], bytes[i + 2]]
  if (size === 1) return a === 0x20 || (a >= 0x09 && a <= 0x0d)
  if (size === 2) return a === 0xc2 && (b === 0x85 || b === 0xa0)
  if (size === 4) return false
  return (a === 0xe1 && b === 0x9a && c === 0x80)
    || (a === 0xe2 && b === 0x80 && (c <= 0x8a || c === 0xa8 || c === 0xa9 || c === 0xaf))
    || (a === 0xe2 && b === 0x81 && c === 0x9f)
    || (a === 0xe3 && b === 0x80 && c === 0x80)
}

/** What `wc -l -w -c -m` counts in `bytes` in a UTF-8 locale, by the rules of
 * conformance/programs/serve-wc: a byte that is part of no character is part
 * of a word. */
export function count(bytes) {
  let lines = 0, words = 0, chars = 0, inWord = false
  for (let i = 0; i < bytes.length;) {
    const size = sequence(bytes, i)
    if (size > 0) chars++
    if (bytes[i] === 0x0a) lines++
    const space = size > 0 && isSpace(bytes, i, size)
    if (!space && !inWord) words++
    inWord = !space
    i += size || 1
  }
  return { lines, words, bytes: bytes.length, chars }
}

/** Refuses a request whose `Host` isn't exactly this server, so another name
 * made to resolve to the loopback address reaches nothing. */
function checkHost(request, host) {
  const given = request.headersDistinct.host ?? []
  if (given.length !== 1 || !/^[^\s/?#@,]+$/.test(given[0])) throw new Refusal(400, 'The Host header is missing or invalid.')
  if (given[0] !== host) throw new Refusal(403, 'This host is not served here.')
}

function checkApi({ headers, method }, origin) {
  if (method === 'OPTIONS') throw new Refusal(403, 'Cross-origin requests are refused.')
  if (headers['sec-fetch-site'] !== 'same-origin') throw new Refusal(403, 'Only this page may use the API.')
  if (headers['x-accord-client'] !== '1') throw new Refusal(403, 'The X-Accord-Client header is required.')
  if (method === 'GET') return
  if (method !== 'POST') throw new Refusal(405, 'Use GET or POST.', { Allow: 'GET, POST' })
  if (headers.origin !== origin) throw new Refusal(403, 'This origin may not submit jobs.')
  if (headers['content-type'] !== 'application/octet-stream') throw new Refusal(415, 'Send the file as application/octet-stream.')
}

function jobHeaders({ headers }) {
  const key = headers['x-accord-job-key']
  if (!key || key.length > 128) throw new Refusal(400, 'The X-Accord-Job-Key header is missing or too long.')
  let filename
  try {
    filename = decodeURIComponent(headers['x-accord-filename'] ?? '')
  } catch {
    filename = ''
  }
  if (!filename) throw new Refusal(400, 'The X-Accord-Filename header is missing or invalid.')
  return { key, filename }
}

async function readBody(request) {
  const chunks = []
  let size = 0
  // A body too large is still read to its end, unkept: closing with bytes
  // unread resets the connection, and the client never sees the refusal.
  for await (const chunk of request) {
    size += chunk.length
    if (size <= MAX_BODY) chunks.push(chunk)
    else chunks.length = 0
  }
  if (size > MAX_BODY) throw new Refusal(413, 'The file is larger than 64 MiB.')
  return Buffer.concat(chunks)
}

/**
 * Starts the host on 127.0.0.1.
 *
 * `onPost(job)` runs once per accepted job, after its body is read and before
 * its result is saved; `job` is `{ id, key, filename, body, counts }`. The
 * answer waits for the promise it returns:
 * - `undefined` saves the result and answers 200 with the row;
 * - `{ status, reason }` saves nothing and answers that status;
 * - a rejection saves nothing and answers 500 with the error's message.
 *
 * A result is saved even when the client has stopped waiting for it.
 *
 * @param {{ stateJsPath?: string, onPost?: (job: object) => unknown, port?: number, rows?: object[] }} options
 *   `stateJsPath` is built when it isn't given; `rows` are results already
 *   saved, newest first.
 */
export async function startStubServer({ stateJsPath, onPost, port = 0, rows: stored = [] } = {}) {
  const rows = [...stored]
  const jobs = new Map()
  let lastId = Math.max(0, ...rows.map(row => row.id))

  const read = name => readFile(new URL(name, import.meta.url))
  async function stateModule() {
    if (stateJsPath) return readFile(stateJsPath)
    const folder = await mkdtemp(join(tmpdir(), 'accord-client-state-'))
    try {
      return await readFile(await buildStateModule(join(folder, 'state.js')))
    } finally {
      await rm(folder, { recursive: true, force: true })
    }
  }
  const script = 'text/javascript; charset=utf-8'
  const assets = new Map([
    ['/', ['text/html; charset=utf-8', await read('index.html')]],
    ['/style.css', ['text/css; charset=utf-8', await read('style.css')]],
    ['/app.js', [script, await read('app.js')]],
    ['/state.js', [script, await stateModule()]],
    // Browsers ask for one; an empty answer keeps a 404 out of their console.
    ['/favicon.ico', ['image/x-icon', '']],
  ])

  async function run(job) {
    let refused
    try {
      refused = await onPost?.(job)
    } catch (error) {
      refused = { status: 500, reason: error?.message }
    }
    if (refused) return { status: refused.status ?? 500, body: { error: refused.reason || 'The count failed.' } }
    const row = { id: job.id, filename: job.filename, ...job.counts }
    rows.unshift(row)
    return { status: 200, body: row }
  }

  /** The outcome of the job `key` names. A repeat of a job under way or saved
   * shares its outcome; a failed one can be tried again. */
  function submit(key, filename, body) {
    let outcome = jobs.get(key)
    if (!outcome) {
      outcome = run({ id: ++lastId, key, filename, body, counts: count(body) })
      jobs.set(key, outcome)
      outcome.then(({ status }) => { if (status !== 200) jobs.delete(key) })
    }
    return outcome
  }

  async function answer(request, api) {
    checkHost(request, `127.0.0.1:${server.address().port}`)
    if (api) {
      checkApi(request, url)
      if (request.method === 'GET') return { status: 200, body: { rows: rows.slice(0, MAX_ROWS) } }
      const { key, filename } = jobHeaders(request)
      return submit(key, filename, await readBody(request))
    }
    const site = request.headers['sec-fetch-site']
    if (request.method === 'OPTIONS' || (site !== undefined && site !== 'none' && site !== 'same-origin')) {
      throw new Refusal(403, 'Cross-origin requests are refused.')
    }
    const asset = assets.get(request.url.split('?')[0])
    if (!asset) throw new Refusal(404, 'Not found.')
    if (request.method !== 'GET' && request.method !== 'HEAD') throw new Refusal(405, 'Use GET.', { Allow: 'GET, HEAD' })
    return { status: 200, type: asset[0], body: asset[1] }
  }

  const server = createServer(async (request, response) => {
    const api = /^\/api\/jobs(\?|$)/.test(request.url)
    let reply
    try {
      reply = await answer(request, api)
    } catch (error) {
      if (error instanceof Refusal) {
        reply = { status: error.status, headers: error.headers, body: { error: error.message } }
      } else if (request.destroyed && !request.complete) {
        return // The client left before sending its whole request.
      } else {
        console.error(error)
        reply = { status: 500, body: { error: 'The server failed.' } }
      }
    }
    const body = reply.type ? reply.body : JSON.stringify(reply.body)
    response.writeHead(reply.status, {
      ...HEADERS,
      ...reply.headers,
      ...(api || !request.complete ? { Connection: 'close' } : {}),
      'Content-Type': reply.type ?? 'application/json; charset=utf-8',
      'Content-Length': Buffer.byteLength(body),
    })
    response.end(body)
  })
  server.listen(port, '127.0.0.1')
  await once(server, 'listening')
  const url = `http://127.0.0.1:${server.address().port}`

  return {
    url,
    port: server.address().port,
    server,
    /** The saved results, newest first. */
    rows,
    async close() {
      const closed = once(server, 'close')
      server.close()
      server.closeAllConnections()
      await closed
    },
  }
}

if (import.meta.main) {
  const host = await startStubServer({ port: Number(process.argv[2] ?? 0) })
  console.log(host.url)
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => host.close())
}
