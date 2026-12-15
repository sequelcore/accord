// Classic worker so Emscripten's pthreads can load the original script.
importScripts('/wasm/z3-built.js')
let ready
self.onmessage = async ({ data: { binary, script, timeout, units } }) => {
  try {
    ready ??= initZ3({ wasmBinary: binary, mainScriptUrlOrBlob: location.origin + '/wasm/z3-built.js' })
    const z3 = await ready
    const config = z3._Z3_mk_config()
    const context = z3._Z3_mk_context_rc(config)
    z3._Z3_del_config(config)
    z3._set_noop_error_handler(context)
    try {
      const input = '(set-option :timeout ' + timeout + ')\n(set-option :rlimit ' + units + ')\n' + script
      const text = await z3.async_call(() => z3.ccall('async_Z3_eval_smtlib2_string',
        'void', ['number', 'string'], [context, input]))
      postMessage({ text })
    } finally {
      z3._Z3_del_context(context)
    }
  } catch (error) {
    postMessage({ error: error.message })
  }
}
