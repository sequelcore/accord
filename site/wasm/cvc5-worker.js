import runCvc5 from './cvc5.js'

// Share the compiled module, never the solver state. Each call runs the CLI
// with fresh memory and the limits from the same checker as native Accord.
let module
self.onmessage = async ({ data: { binary, script, timeout, units } }) => {
  try {
    module ??= binary
    const input = new TextEncoder().encode(script)
    let offset = 0
    const lines = []
    await runCvc5({
      arguments: ['--lang', 'smt2', '--mbqi', '--tlimit-per=' + timeout, '--rlimit-per=' + units, '-'],
      stdin: () => offset < input.length ? input[offset++] : null,
      print: line => lines.push(line),
      instantiateWasm(imports, done) {
        const instance = new WebAssembly.Instance(module, imports)
        done(instance, module)
        return instance.exports
      },
    })
    postMessage({ text: lines.join('\n') })
  } catch (error) {
    postMessage({ error: error.message })
  }
}
