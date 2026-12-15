// Build outside the site tree. Only the opt-in local server serves these files.
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

const root = fileURLToPath(new URL('../../', import.meta.url))
const output = join(root, 'target/playground')
mkdirSync(output, { recursive: true })
execFileSync('cargo', ['rustc', '--locked', '--target-dir', 'target', '-p', 'accord',
  '--target', 'wasm32-unknown-unknown', '--release', '--lib', '--crate-type', 'cdylib',
  '--', '-C', 'link-arg=-zstack-size=8388608'], { cwd: root, stdio: 'inherit' })

if (!process.argv.includes('--cached-cvc5')) await import('./build-cvc5.js')

const z3 = new URL('node_modules/z3-solver/build/', import.meta.url)
for (const [name, file] of [
  ['z3', new URL('z3-built.wasm', z3)],
  ['cvc5', join(output, 'cvc5.wasm')],
]) {
  writeFileSync(join(output, name + '.gz'), gzipSync(readFileSync(file)))
}
