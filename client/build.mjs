// Builds the client's state machines as the JavaScript module the page imports.
// Usage: node client/build.mjs <out.js> [accord binary]
import { execFile } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { stripTypeScriptTypes } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { promisify } from 'node:util'

const root = resolve(import.meta.dirname, '..')
const program = 'conformance/programs/file-counter-ui'

function findAccord() {
  if (process.env.ACCORD_BIN) return process.env.ACCORD_BIN
  const name = process.platform === 'win32' ? 'accord.exe' : 'accord'
  const built = ['debug', 'release'].map(profile => join(root, 'target', profile, name))
  return built.find(file => existsSync(file)) ?? name
}

/** `source` without its types: esbuild's work where the site's packages are
 * installed, otherwise Node's own. */
async function strip(source) {
  const file = new URL('../site/node_modules/esbuild/lib/main.js', import.meta.url)
  if (!existsSync(file)) return stripTypeScriptTypes(source)
  const { default: esbuild } = await import(file.href)
  try {
    return (await esbuild.transform(source, { loader: 'ts', format: 'esm', target: 'es2022' })).code
  } finally {
    // A running esbuild keeps its executable locked on Windows.
    await esbuild.stop()
  }
}

/** Checks the program, builds it and writes its module to `outFile`, whose
 * full path it resolves with. Rejects, writing nothing, unless every
 * obligation is proved. The solvers come from `ACCORD_Z3` and `ACCORD_CVC5`. */
export async function buildStateModule(outFile, accordBin = findAccord()) {
  const out = resolve(outFile)
  const folder = await mkdtemp(join(tmpdir(), 'accord-client-'))
  try {
    await promisify(execFile)(accordBin, ['build', program, '--out', folder], { cwd: root, maxBuffer: 2 ** 26 })
      .catch(error => {
        throw new Error(`accord build ${program} failed:\n${error.stdout ?? ''}${error.stderr || error.message}`, { cause: error })
      })
    const modules = await readdir(folder)
    if (modules.length !== 1) throw new Error(`${program} must build to one module, not ${modules.join(', ')}`)
    const code = await strip(await readFile(join(folder, modules[0]), 'utf8'))
    await mkdir(dirname(out), { recursive: true })
    await writeFile(out, code)
    return out
  } finally {
    await rm(folder, { recursive: true, force: true })
  }
}

if (import.meta.main) {
  const [outFile, accordBin] = process.argv.slice(2)
  if (!outFile) {
    console.error('usage: node client/build.mjs <out.js> [accord binary]')
    process.exit(2)
  }
  console.log(await buildStateModule(outFile, accordBin))
}
