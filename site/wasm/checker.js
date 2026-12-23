// One check per worker. Only the compiler worker waits synchronously.
// A failed transport ends the check, never supplying a partial solver answer.
const decoder = new TextDecoder('utf-8', { fatal: true })
self.onmessage = async ({ data: { source, module, pipe } }) => {
  try {
    const length = new Int32Array(pipe, 0, 1)
    const reply = pipe && new Uint8Array(pipe, 4)
    const view = (pointer, size) => new Uint8Array(instance.exports.memory.buffer, pointer, size)
    const instance = await WebAssembly.instantiate(module, {
      playground: {
        read_source(pointer, size) {
          view(pointer, size).set(source)
        },
        write_standing(pointer, size) {
          postMessage({ standing: decoder.decode(view(pointer, size)) })
        },
        write_output(pointer, size) {
          if (size > 2 ** 20) throw new Error('Compiler output exceeds 1 MiB.')
          const result = JSON.parse(decoder.decode(view(pointer, size)))
          postMessage(pipe ? { receipt: result } : { declarations: result })
        },
        solve(solver, pointer, size, dest, capacity, timeout, units) {
          if (!pipe) throw new Error('Editor queries cannot invoke solvers.')
          Atomics.store(length, 0, 0)
          postMessage({ solver, script: decoder.decode(view(pointer, size)), timeout, units })
          Atomics.wait(length, 0, 0, timeout + 5000)
          const n = Atomics.load(length, 0)
          if (n <= 0 || n > capacity || n > reply.length) throw new Error('Missing or invalid solver reply.')
          view(dest, n).set(reply.subarray(0, n))
          return n
        },
      },
      // Native runtime exports are linked into the cdylib. Executing a
      // native allocation during a browser check would be a compiler bug.
      env: {
        malloc() { throw new Error('Unexpected native allocation.') },
        realloc() { throw new Error('Unexpected native reallocation.') },
        free() { throw new Error('Unexpected native deallocation.') },
      },
    })
    if (pipe) instance.exports.check_file(source.length)
    else instance.exports.analyze_file(source.length)
  } catch (error) {
    postMessage({ error: error.message })
  }
}
