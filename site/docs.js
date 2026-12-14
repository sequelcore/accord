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
const routes = Object.keys(pages)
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
        if (!/^(https?:|#|mailto:)/.test(token.href)) {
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
const [head, home, playground, docs, tail] = read('index.html')
  .replace('{{fault}}', retryVariant('axios-retry-status-fault'))
  .replace('{{fixed}}', retryVariant('axios-retry'))
  .split(/<!-- (?:home|playground|docs|end) -->/)

export function page(route) {
  const article = articles.get(route)
  if (!article && route !== '/' && route !== '/playground') return
  const name = pages[route]?.[0] ?? (route === '/' ? 'Home' : 'Playground')
  const nav = routes.map(key =>
    `<a href="${key}"${route === key ? ' aria-current="page"' : ''}>${pages[key][0]}</a>`).join('')
  const template = head + (article ? docs : route === '/' ? home : playground) + tail
  return template.replace('{{title}}', name).replace('{{mode}}', article ? 'docs' : name.toLowerCase())
    .replace('{{nav}}', nav).replace('{{outline}}', article?.outline.join('') ?? '')
    .replace('{{article}}', () => article?.html ?? '')
}
