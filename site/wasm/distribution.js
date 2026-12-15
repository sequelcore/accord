import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { gunzipSync } from 'node:zlib'

const site = resolve(import.meta.dirname, '..')
const root = dirname(site)
const distribution = join(root, 'target/playground/distribution')

function read(file) {
  const text = readFileSync(file, 'utf8')
  if (!text.trim()) throw new Error('Empty notice: ' + file)
  return text
}

export function notices(editorInputs) {
  const sections = [
    'Accord and Accord Runtime',
    read(join(root, 'LICENSE-MIT')),
    'HTTP retry example adapted from axios-retry 4.5.0, Copyright 2019 Softonic International S.A.\n' +
      'Ported to Accord with contracts, examples and a deliberately faulty variant.',
    read(join(root, 'LICENSE-APACHE')),
  ]
  const packages = new Set(['node_modules/@fontsource-variable/geist', 'node_modules/@fontsource-variable/geist-mono'])
  for (const input of editorInputs) {
    if (!input.includes('node_modules/')) continue
    let dir = dirname(input)
    while (dirname(dir) !== dir && !existsSync(join(site, dir, 'package.json'))) dir = dirname(dir)
    if (!dir.includes('node_modules')) throw new Error('Unknown editor dependency: ' + input)
    packages.add(dir)
  }
  packages.add('wasm/node_modules/z3-solver')
  for (const dir of packages) {
    const pkg = JSON.parse(read(join(site, dir, 'package.json')))
    if (!['MIT', 'OFL-1.1'].includes(pkg.license)) throw new Error('Review license for ' + pkg.name)
    sections.push(pkg.name + ' ' + pkg.version, read(join(site, dir, pkg.name === 'z3-solver' ? 'LICENSE.txt' : 'LICENSE')))
  }
  const run = (cmd, ...args) => execFileSync(cmd, args, { cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 ** 2 }).trim()
  const target = 'wasm32-unknown-unknown'
  const metadata = JSON.parse(run('cargo', 'metadata', '--format-version', '1', '--locked', '--offline', '--filter-platform', target))
  const linked = new Set(run('cargo', 'tree', '--locked', '--offline', '-p', 'accord', '--target', target,
    '--edges', 'normal', '--prefix', 'none', '--no-dedupe', '--format', '{p}').split(/\r?\n/))
  for (const pkg of metadata.packages) {
    const label = pkg.name + ' v' + pkg.version
    if (metadata.workspace_members.includes(pkg.id)) {
      linked.delete(label + ' (' + dirname(pkg.manifest_path) + ')')
      continue
    }
    if (!linked.delete(label)) continue
    if (!['MIT', 'MIT OR Apache-2.0', 'Apache-2.0 OR MIT', 'Unlicense OR MIT'].includes(pkg.license)) {
      throw new Error('Review license for ' + label)
    }
    sections.push(label, read(join(dirname(pkg.manifest_path), pkg.name === 'generic-array' ? 'LICENSE' : 'LICENSE-MIT')))
  }
  if (linked.size) throw new Error('Missing Rust notices for ' + [...linked].join(', '))
  const rust = join(run('rustc', '--print', 'sysroot'), 'share/doc/rust/COPYRIGHT-library.html')
  return { text: sections.join('\n\n'), rust: read(rust) }
}

export function solverFiles(assets) {
  const checksums = read(join(distribution, 'SHA256SUMS'))
  const files = new Map()
  for (const name of ['cvc5.js', 'cvc5.wasm', 'cvc5-notices.txt', 'cvc5-source.tar.gz', 'cvc5-relink.tar.xz']) {
    const data = name === 'cvc5.js' ? assets.get('/wasm/cvc5.js')[1]
      : name === 'cvc5.wasm' ? gunzipSync(assets.get('/wasm/cvc5.gz')[1])
      : readFileSync(join(distribution, name))
    const hash = createHash('sha256').update(data).digest('hex')
    if (!data.length || !checksums.split(/\r?\n/).includes(hash + '  ' + name)) {
      throw new Error('Rebuild cvc5 and its distribution files together: ' + name)
    }
    if (name !== 'cvc5.js' && name !== 'cvc5.wasm') files.set(name, data)
  }
  const z3 = readFileSync(join(import.meta.dirname, 'node_modules/z3-solver/build/z3-built.wasm'))
  if (!gunzipSync(assets.get('/wasm/z3.gz')[1]).equals(z3)) throw new Error('Rebuild the Z3 browser assets')
  files.set('SHA256SUMS.txt', checksums)
  return files
}
