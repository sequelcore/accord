import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

const root = fileURLToPath(new URL('../../', import.meta.url))
const output = join(root, 'target/playground')

// The upstream browser zip targets the page only. Build from the pinned
// source without modifying the solver or bypassing its environment checks.
const context = join(output, 'source')
mkdirSync(context, { recursive: true })
const archive = join(context, 'src.tar.gz')
const digest = '795099b277bfa79a3c9a11c8d3fec780452031dc89ddcc170003963aa3521343'
let source
if (existsSync(archive)) {
  source = readFileSync(archive)
} else {
  const response = await fetch('https://codeload.github.com/cvc5/cvc5/tar.gz/refs/tags/cvc5-1.4.2')
  if (!response.ok) throw new Error('cvc5 download failed: ' + response.status)
  source = new Uint8Array(await response.arrayBuffer())
}
if (createHash('sha256').update(source).digest('hex') !== digest) {
  throw new Error('cvc5 source checksum mismatch: ' + archive)
}
if (!existsSync(archive)) writeFileSync(archive, source)
for (const file of ['cvc5.Dockerfile', 'package-cvc5.sh']) {
  copyFileSync(new URL(file, import.meta.url), join(context, file))
}
execFileSync('docker', ['build', '--file', 'site/wasm/cvc5.Dockerfile',
  '--output', 'type=local,dest=target/playground', context], { cwd: root, stdio: 'inherit' })
