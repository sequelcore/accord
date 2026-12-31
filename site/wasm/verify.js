const encoder = new TextEncoder()
const standings = new Set(['verified', 'no_postcondition', 'failed', 'incomplete', 'unverified'])
let assets
let compiled

function compilerModule() {
  return compiled ??= WebAssembly.compileStreaming(fetch('/wasm/accord.wasm')).catch(error => {
    compiled = undefined
    throw error
  })
}

// The editor requests an index once per document, independently of checking.
export async function declarations(text, signal) {
  const source = encoder.encode(text)
  if (!source.length || source.length > 16384) return {}
  const module = await compilerModule()
  signal.throwIfAborted()
  const worker = new Worker('/wasm/checker.js')
  const { promise, resolve, reject } = Promise.withResolvers()
  const abort = () => reject(signal.reason)
  signal.addEventListener('abort', abort, { once: true })
  try {
    worker.onerror = event => reject(new Error(event.message))
    worker.onmessage = ({ data }) => data.declarations
      ? resolve(data.declarations) : reject(new Error(data.error))
    worker.postMessage({ module, source })
    return await promise
  } finally {
    signal.removeEventListener('abort', abort)
    worker.terminate()
  }
}

async function binary(name) {
  const response = await fetch('/wasm/' + name + '.gz')
  if (!response.ok) throw new Error('Could not load ' + name)
  const stream = response.body.pipeThrough(new DecompressionStream('gzip'))
  return new Uint8Array(await new Response(stream).arrayBuffer())
}

export async function check(source, signal, onStanding, onReady) {
  const file = encoder.encode(source)
  if (!file.length || file.length > 16384) throw new Error('Enter a program up to 16 KiB.')
  if (!crossOriginIsolated) throw new Error('Browser verification requires cross-origin isolation.')
  signal.throwIfAborted()
  assets ??= Promise.all([
    compilerModule(),
    binary('cvc5').then(bytes => WebAssembly.compile(bytes)),
    binary('z3'),
  ]).catch(error => {
    assets = undefined
    throw error
  })
  const loading = Promise.withResolvers()
  const cancelLoad = () => loading.reject(signal.reason)
  signal.addEventListener('abort', cancelLoad, { once: true })
  const [module, cvc, z3] = await Promise.race([assets, loading.promise])
    .finally(() => signal.removeEventListener('abort', cancelLoad))
  signal.throwIfAborted()
  onReady?.()
  const pipe = new SharedArrayBuffer(4 + 2 ** 20)
  const length = new Int32Array(pipe, 0, 1)
  const compiler = new Worker('/wasm/checker.js')
  let standing
  const solvers = new Map()
  const { promise, resolve, reject } = Promise.withResolvers()
  const abort = () => reject(signal.reason)
  const failure = event => reject(new Error(event.message || 'Worker failed.'))
  function answer(text) {
    if (!text) throw new Error('Empty solver reply.')
    const bytes = encoder.encode(text)
    new Uint8Array(pipe, 4).set(bytes)
    Atomics.store(length, 0, bytes.length)
    Atomics.notify(length, 0)
  }
  signal.addEventListener('abort', abort, { once: true })
  try {
    compiler.onerror = failure
    compiler.onmessage = ({ data }) => {
      try {
        signal.throwIfAborted()
        if (!data || typeof data !== 'object') throw new DOMException('Invalid checker message.', 'DataError')
        if (data.error) throw new Error(data.error)
        if ('standing' in data) {
          if (standing || !standings.has(data.standing) || Object.keys(data).length !== 1) {
            throw new DOMException('Invalid verification standing.', 'DataError')
          }
          standing = data.standing
          onStanding?.(standing)
        } else if (data.receipt) {
          const receipt = data.receipt
          if (standing && receipt.standing !== standing) {
            throw new DOMException('Inconsistent verification standing.', 'DataError')
          }
          const valid = receipt.status === 'checked' ? standings.has(receipt.standing)
            : receipt.status === 'rejected' && receipt.standing === null
          if (!valid || !Array.isArray(receipt.definitions) || !Array.isArray(receipt.diagnostics)) {
            throw new DOMException('Invalid receipt.', 'DataError')
          }
          resolve(receipt)
        } else if (data.solver === 0 || data.solver === 1) {
          let solver = solvers.get(data.solver)
          if (!solver) {
            solver = data.solver === 0 ? new Worker('/wasm/z3.js')
              : new Worker('/wasm/cvc5-worker.js', { type: 'module' })
            solvers.set(data.solver, solver)
            solver.onerror = failure
            solver.onmessage = ({ data }) => {
              try {
                if (data.error) throw new Error(data.error)
                answer(data.text)
              } catch (error) { reject(error) }
            }
            data.binary = data.solver === 0 ? z3 : cvc
          }
          solver.postMessage(data)
        } else throw new DOMException('Invalid checker message.', 'DataError')
      } catch (error) { reject(error) }
    }
    compiler.postMessage({ module, source: file, pipe })
    return await promise
  } finally {
    signal.removeEventListener('abort', abort)
    compiler.terminate()
    for (const solver of solvers.values()) solver.terminate()
  }
}
