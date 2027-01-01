import { execFile, spawn } from 'node:child_process'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const windows = process.platform === 'win32'
const binary = resolve(import.meta.dirname, '../target/debug/accord' + (windows ? '.exe' : ''))

// Stop only this check and the solvers it started.
function stop(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode) return
  if (windows) {
    execFile('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true },
      error => { if (error) child.kill() })
  } else {
    try { process.kill(-child.pid, 'SIGKILL') }
    catch (error) { if (error.code !== 'ESRCH') child.kill() }
  }
}

export async function check(source, disconnect) {
  const dir = await mkdtemp(join(tmpdir(), 'accord-play-'))
  const file = join(dir, 'play.accord')
  const signal = AbortSignal.any([disconnect, AbortSignal.timeout(60000)])
  try {
    await writeFile(file, source)
    signal.throwIfAborted()
    const child = spawn(binary, ['check', file, '--json'], {
      // Match the browser's fresh receipt and discard evidence with the source.
      env: { ...process.env, ACCORD_LEDGER_DIR: join(dir, 'ledger') },
      detached: !windows, windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'],
    })
    const abort = () => stop(child)
    signal.addEventListener('abort', abort, { once: true })
    const chunks = []
    let bytes = 0
    try {
      const code = await new Promise((done, reject) => {
        child.once('error', reject)
        child.once('close', done)
        child.stdout.on('data', chunk => {
          if (bytes > 2 ** 20) return
          bytes += chunk.length
          if (bytes > 2 ** 20) abort()
          else chunks.push(chunk)
        })
      })
      signal.throwIfAborted()
      if (bytes > 2 ** 20) throw new Error('Receipt exceeds 1 MiB.')
      const json = Buffer.concat(chunks).toString('utf8')
      const receipt = JSON.parse(json.replaceAll(JSON.stringify(file), '"play.accord"'))
      const expected = { verified: 0, no_postcondition: 0, failed: 1, incomplete: 3, unverified: 3 }
      const valid = receipt.status === 'checked'
        ? expected[receipt.standing] === code
        : ['rejected', 'unavailable'].includes(receipt.status) && receipt.standing === null && code === 4
      if (!valid || receipt.receipt !== 19) throw new Error('Unexpected compiler receipt.')
      return receipt
    } finally {
      signal.removeEventListener('abort', abort)
    }
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 6 })
  }
}
