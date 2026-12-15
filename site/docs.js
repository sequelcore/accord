import { readFileSync } from 'node:fs'
import { posix } from 'node:path'
import GithubSlugger from 'github-slugger'
import { Marked } from 'marked'
import { classHighlighter, highlightCode } from '@lezer/highlight'
import { accordLanguage } from './language.js'

export const read = path => readFileSync(new URL(path, import.meta.url), 'utf8')
const parser = read('../crates/accord/src/syntax/parser.rs')
export const keywords = parser.split('fn is_keyword(')[1].split('}')[0].match(/"[a-z_]+"/g)
  .map(word => word.slice(1, -1))
const { language } = accordLanguage(keywords)

function highlight(source) {
  let html = ''
  highlightCode(source, language.parser.parse(source), classHighlighter, (text, classes) => {
    const safe = text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
    html += classes ? `<span class="${classes}">${safe}</span>` : safe
  }, () => { html += '\n' })
  return `<pre><code class="language-accord">${html}</code></pre>`
}

const pages = {
  '/docs': ['Introduction', 'README.md'],
  '/learn': ['Write a contract', 'docs/learn.md'],
  '/run': ['First program', 'docs/run.md'],
  '/receipt': ['Verification results', 'docs/receipt.md'],
  '/concepts': ['Concepts', 'docs/concepts.md'],
  '/syntax': ['Syntax', 'docs/syntax.md'],
  '/diff': ['Compare contracts', 'docs/diff.md'],
  '/typescript': ['TypeScript', 'docs/typescript.md'],
  '/native': ['Native code', 'docs/native.md'],
}
export const routes = Object.keys(pages)
export const index = []
export const programs = []
const articles = new Map()
const plain = html => html.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim()
  .replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&')

for (const route of routes) {
  const [name, path] = pages[route]
  const slugger = new GithubSlugger()
  const outline = []
  const markdown = new Marked({
    renderer: {
      html(token) {
        // The site header already displays the README's knot.
        if (path === 'README.md' && token.text.startsWith('<img src="site/accord.svg"')) return ''
        return false
      },
      heading({ depth, tokens, text }) {
        const id = slugger.slug(text.replaceAll('`', ''))
        const title = this.parser.parseInline(tokens)
        if (depth > 1) outline.push(`<a href="#${id}">${title}</a>`)
        return `<h${depth} id="${id}">${title}</h${depth}>`
      },
      link(token) {
        // Links to the public site stay on whichever copy of the site is open.
        token.href = token.href.replace(/^https:\/\/accord\.sequel\.com\.mx(?=\/)/, '')
        if (!/^(https?:|#|mailto:|\/)/.test(token.href)) {
          const [file, hash] = token.href.split('#')
          const dest = posix.join(posix.dirname(path), file)
          const local = routes.find(key => pages[key][1] === dest)
          const github = 'https://github.com/sequelcore/accord/blob/main/'
          token.href = (local ?? github + dest) + (hash ? '#' + hash : '')
        }
        return false
      },
      code(token) {
        if (token.lang === 'accord excerpt') return highlight(token.text)
        if (token.lang !== 'accord') return false
        const id = programs.push(token.text) - 1
        return highlight(token.text) +
          `<a class="try" href="/playground?example=${id}">Open in playground</a>`
      },
    },
  })
  const html = markdown.parse(read('../' + path))
  for (const chunk of html.split(/(?=<h[1-6] id=")/)) {
    const heading = chunk.match(/^<h\d id="([^"]+)">(.+?)<\/h\d>/)
    if (!heading) continue
    index.push({ name, title: plain(heading[2]), href: route + '#' + heading[1], text: plain(chunk) })
  }
  articles.set(route, { html, outline })
}

function retryVariant(folder) {
  const source = read('../conformance/programs/' + folder + '/retry.accord')
    .replace(/^\/\/ (expect|open):.*\r?\n/gm, '')
  return programs.push(source.replaceAll('\r\n', '\n')) - 1
}
// Append the gallery after the documentation programs and the original
// retry pair so existing numbered links still refer to the same source.
export const faultId = retryVariant('axios-retry-status-fault')
export const fixedId = retryVariant('axios-retry')
function sample(name) {
  return programs.push(read('examples/' + name + '.accord').replaceAll('\r\n', '\n')) - 1
}
export const lessons = [
  [0, 'Safe increment', 'Remove the requires line. Can a number get too large to add one?'],
  [sample('bank-transfer'), 'Bank transfer', 'Send 10 between accounts. Try crediting 11 instead and check the total balance.'],
  [faultId, 'HTTP retry policy', 'Each example checks one input. Accord checks the contract for every allowed input. Try changing the retry limit.'],
  [sample('discount'), 'Discount calculator', 'The first matching row wins. Swap the two price thresholds and see which orders change.'],
  [sample('order'), 'Order lifecycle', 'An order needs payment before shipping. Try removing the guard on ship.'],
  [sample('agent'), 'AI agent permissions', 'An agent may read freely. Can you allow a write without approval and still satisfy the contract?'],
]
export const starterId = sample('starter')
// A challenge is solved when the check verifies and every original
// `ensures` line is still there, so deleting the contract doesn't count.
export const challenges = [
  [sample('challenge-clamp'), 'Keep a value in range', 'Make every check pass without changing the contract.'],
  [sample('challenge-shipping'), 'Fix a decision table', 'Make every check pass without changing the contract.'],
  [sample('challenge-absolute'), 'Absolute value', 'Make every check pass. Keep both ensures lines.'],
]
const option = ([id, title, hint], extra = '') =>
  `<option value="${id}" data-hint="${hint}"${extra}>${title}</option>`
const [head, home, playground, docs, tail] = read('index.html')
  .replace('{{fault}}', faultId)
  .replace('{{starter}}', starterId)
  .replace('{{options}}', lessons.map(entry => option(entry)).join(''))
  .replace('{{challenges}}', challenges.map(entry => option(entry, ' data-challenge')).join(''))
  .split(/<!-- (?:home|playground|docs|end) -->/)

export function page(route, browser = false) {
  const article = articles.get(route)
  if (!article && route !== '/' && route !== '/playground') return
  const name = pages[route]?.[0] ?? (route === '/' ? 'Home' : 'Playground')
  const nav = routes.map(key =>
    `<a href="${key}"${route === key ? ' aria-current="page"' : ''}>${pages[key][0]}</a>`).join('')
  const template = head + (article ? docs : route === '/' ? home : playground) + tail
  return template.replace('{{title}}', name).replace('{{mode}}', article ? 'docs' : name.toLowerCase())
    .replace('{{checker}}', browser ? 'browser' : 'local')
    .replace('{{where}}', browser ? ' in your browser' : '')
    .replace('{{help}}', browser ? 'a keyword or function' : 'a keyword')
    .replace('{{privacy}}', browser ? 'This is the Accord checker itself, compiled to WebAssembly with the Z3 and cvc5 solvers. ' +
      'It runs in your browser on the code you write: no result is precomputed, and your code is not sent anywhere.'
      : 'This local site checks your code with the Accord on your machine.')
    .replace('{{nav}}', nav).replace('{{outline}}', article?.outline.join('') ?? '')
    .replace('{{article}}', () => article?.html ?? '')
}
