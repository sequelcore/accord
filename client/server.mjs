// The gateway between the client and a running `accord serve`, which refuses
// every request a browser marks as a page's. It serves the page, passes each
// file on to the service as it arrives, and reads the saved results from the
// service's database. It stores nothing and never sends a job twice.
// Usage: node client/server.mjs --service-port <port> --db <path> [--port <port>] [--state-js <path>]
import { once } from 'node:events'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { createServer, request as send } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { text } from 'node:stream/consumers'
import { parseArgs } from 'node:util'
import { buildStateModule } from './build.mjs'

/** The most rows a list holds: the `History` machine's bound. */
const MAX_ROWS = 50
/** How long reading the results waits for a lock. It stops the whole gateway. */
const BUSY_MS = 250

const HEADERS = {
  'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  'X-Content-Type-Options': 'nosniff',
  'Cross-Origin-Resource-Policy': 'same-origin',
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Vary': 'Origin, Sec-Fetch-Site, Sec-Fetch-Mode, Sec-Fetch-Dest',
  'Cache-Control': 'no-store',
}

/** What the page is told when the service refuses a job with a status of its
 * own. The reason of a 400 is the program's, and is passed on. */
const SERVICE_REFUSALS = {
  413: 'The file is too large.',
  431: 'The file name is too long.',
  500: 'The counting service failed.',
  503: 'The counting service is busy. Try again.',
}

/** A request refused, with the status and reason it is answered with. */
class Refusal extends Error {
  constructor(status, reason, headers = {}) {
    super(reason)
    this.status = status
    this.headers = headers
  }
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

function jobHeaders({ headers, headersDistinct }) {
  const [key, ...keys] = headersDistinct['x-accord-job-key'] ?? []
  if (!key || keys.length || key.length > 128) throw new Refusal(400, 'The X-Accord-Job-Key header is missing or invalid.')
  const names = headersDistinct['x-accord-filename'] ?? []
  let filename
  try {
    filename = decodeURIComponent(names[0] ?? '')
  } catch {
    filename = ''
  }
  if (!filename || names.length !== 1) throw new Refusal(400, 'The X-Accord-Filename header is missing or invalid.')
  // The service needs the length before the body, which isn't held here.
  if (headers['content-length'] === undefined) throw new Refusal(411, 'The Content-Length header is required.')
  return { key, filename, length: headers['content-length'] }
}

/** The row the service answered with: six numbers, then the file name, which
 * may hold a tab itself. */
function storedRow(answer, jobKey) {
  const fields = /^(\d+)\t(\d+)\t(\d+)\t(\d+)\t(\d+)\t(\d+)\t([^]+)$/.exec(answer)
  const [id, lines, words, bytes, chars, maxLine] = fields?.slice(1, 7).map(Number) ?? []
  if (![id, lines, words, bytes, chars, maxLine].every(Number.isSafeInteger)) {
    throw new Refusal(502, 'The counting service sent an invalid result.')
  }
  return { id, jobKey, filename: fields[7], lines, words, bytes, chars, maxLine }
}

/**
 * Passes a job on to the service as its body arrives, and gives the row it
 * answers with. When the client leaves, the service's connection is closed at
 * once, so a body cut short is never counted.
 */
async function forward(request, response, servicePort) {
  const { key, filename, length } = jobHeaders(request)
  // Not `fetch`, which adds the `Sec-Fetch-Mode` the service refuses.
  const upstream = send({
    host: '127.0.0.1',
    port: servicePort,
    method: 'POST',
    path: '/',
    agent: false,
    headers: {
      'Host': `127.0.0.1:${servicePort}`,
      'Content-Type': 'application/octet-stream',
      'Content-Length': length,
      'X-Accord-Job-Key': encodeURIComponent(key),
      'X-Accord-Filename': encodeURIComponent(filename),
    },
  })
  const abandon = () => upstream.destroy()
  response.once('close', abandon)
  // An error after the answer has begun, such as a write the service no longer
  // reads, would end the process without a listener.
  upstream.on('error', () => {})
  request.pipe(upstream)
  try {
    const [answer] = await once(upstream, 'response')
    const { statusCode: status } = answer
    if (status !== 200 && status !== 400) {
      throw new Refusal(status in SERVICE_REFUSALS ? status : 502, SERVICE_REFUSALS[status] ?? `The counting service answered ${status}.`)
    }
    const said = await text(answer)
    if (status === 400) throw new Refusal(400, said)
    return storedRow(said, key)
  } catch (error) {
    if (error instanceof Refusal) throw error
    // The job may be stored all the same: only the page can tell whether to
    // send it again, under the same key.
    throw new Refusal(502, 'The counting service did not answer.')
  } finally {
    response.off('close', abandon)
    request.unpipe(upstream)
    upstream.destroy()
    // The client hears a refusal only once its whole body is read.
    request.resume()
    if (!request.complete && !request.destroyed) await once(request, 'close').catch(() => {})
  }
}

/** The latest results, newest first; none before the service stores the first. */
function savedRows(dbPath) {
  if (!existsSync(dbPath)) return []
  let db
  try {
    db = new DatabaseSync(dbPath, { readOnly: true, timeout: BUSY_MS })
    db.exec('PRAGMA query_only = ON')
    if (!db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'jobs'").get()) return []
    return db.prepare('SELECT id, job_key, filename, lines, words, bytes, chars, max_line FROM jobs ORDER BY id DESC LIMIT ?').all(MAX_ROWS)
      .map(({ job_key: jobKey, max_line: maxLine, id, filename, lines, words, bytes, chars }) =>
        ({ id, jobKey, filename, lines, words, bytes, chars, maxLine }))
  } catch (error) {
    // SQLITE_BUSY, extended or not.
    if ((error.errcode & 0xff) === 5) throw new Refusal(503, 'The saved results are busy. Try again.')
    throw error
  } finally {
    db?.close()
  }
}

/**
 * Starts the gateway on 127.0.0.1.
 *
 * @param {{ stateJsPath?: string, servicePort: number, dbPath: string, port?: number }} options
 *   `stateJsPath` is built when it isn't given. `servicePort` is where
 *   `accord serve` listens, and `dbPath` the file its `--db` names, which is
 *   only ever read here.
 */
export async function startGateway({ stateJsPath, servicePort, dbPath, port = 0 }) {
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

  async function answer(request, response, api) {
    checkHost(request, `127.0.0.1:${server.address().port}`)
    if (api) {
      checkApi(request, url)
      if (request.method === 'GET') return { status: 200, body: { rows: savedRows(dbPath) } }
      return { status: 200, body: await forward(request, response, servicePort) }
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
      reply = await answer(request, response, api)
    } catch (error) {
      if (error instanceof Refusal) {
        reply = { status: error.status, headers: error.headers, body: { error: error.message } }
      } else {
        console.error(error)
        reply = { status: 500, body: { error: 'The server failed.' } }
      }
    }
    if (response.destroyed) return // The client left before its answer.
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
    async close() {
      const closed = once(server, 'close')
      server.close()
      server.closeAllConnections()
      await closed
    },
  }
}

const USAGE = 'usage: node client/server.mjs --service-port <port> --db <path> [--port <port>] [--state-js <path>]'

/** The options `args` give, or `undefined` when they aren't the usage's. */
function commandLine(args) {
  const port = value => /^\d{1,5}$/.test(value) && Number(value) <= 65_535 ? Number(value) : undefined
  let values
  try {
    const option = { type: 'string' }
    values = parseArgs({ args, options: { 'service-port': option, 'db': option, 'port': option, 'state-js': option } }).values
  } catch {
    return undefined
  }
  const options = { servicePort: port(values['service-port']), dbPath: values.db, port: port(values.port ?? '0'), stateJsPath: values['state-js'] }
  return options.servicePort && options.dbPath && options.port !== undefined ? options : undefined
}

if (import.meta.main) {
  const options = commandLine(process.argv.slice(2))
  if (!options) {
    console.error(USAGE)
    process.exit(2)
  }
  const gateway = await startGateway(options)
  console.log(gateway.url)
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => gateway.close())
}
