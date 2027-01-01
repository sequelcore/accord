import { readFileSync } from 'node:fs'
import { posix } from 'node:path'
import GithubSlugger from 'github-slugger'
import { Marked } from 'marked'
import { classHighlighter, highlightCode } from '@lezer/highlight'
import { accordLanguage } from './language.js'

export const read = path => readFileSync(new URL(path, import.meta.url), 'utf8')
const parser = read('../crates/accord/src/syntax/parser.rs')
// Only the match patterns are reserved words. The arms return diagnostic labels.
const patterns = parser.split('fn reserved_for(')[1].split('}')[0]
export const keywords = Array.from(patterns.matchAll(/"([a-z_]+)"\s*(?=\||=>)/g), match => match[1])
const { language } = accordLanguage(keywords)

function highlight(source) {
  let html = ''
  highlightCode(source, language.parser.parse(source), classHighlighter, (text, classes) => {
    const safe = text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
    html += classes ? `<span class="${classes}">${safe}</span>` : safe
  }, () => { html += '\n' })
  return `<pre><code class="language-accord">${html}</code></pre>`
}

// Each page's description is what search results and link previews show.
const pages = {
  '/docs': ['Introduction', 'README.md',
    'Get started with Accord: build the compiler, install the solvers, and check or run your first program.'],
  '/why': ['Why Accord?', 'docs/why.md',
    'Why we built Accord to check the work of coding agents and spot changes that weaken a function’s guarantees.'],
  '/learn': ['Write a contract', 'docs/learn.md',
    'Write your first Accord contract: describe the inputs, state what the result guarantees, and let Accord find the input that breaks it.'],
  '/run': ['First program', 'docs/run.md',
    'Run an Accord program with accord run: it checks the program first, then runs it with your arguments.'],
  '/receipt': ['Verification results', 'docs/receipt.md',
    'Read what accord check reports: proved, refuted and undecided obligations, examples, counterexamples, exit codes and the proof cache.'],
  '/concepts': ['Concepts', 'docs/concepts.md',
    'The terms behind an Accord verification result: who stands behind each statement, what an obligation is, and what an open case means.'],
  '/checking': ['How a check works', 'docs/checking.md',
    'How Accord reaches each verification outcome: replaying counterexamples, undecided reasons, blocked conclusions, machine exploration and mutation.'],
  '/syntax': ['Syntax', 'docs/syntax.md',
    'Accord syntax at a glance: a complete example, every kind of declaration, naming and layout, and a map of the language reference.'],
  '/llm': ['Coding agent reference', 'docs/LLM.md',
    'Write and check Accord in one page. Look up syntax, types, contracts, effects, machines, packages, commands and verification outcomes.'],
  '/contracts': ['Functions and contracts', 'docs/contracts.md',
    'Accord contract clauses: intent, requires, ensures and open when, decision tables, recursion with decreases, and spec functions.'],
  '/types': ['Types and values', 'docs/types.md',
    'Accord types and values: integers, text, lists, bytes, maps, sets, records, enums, match and the built-in order.'],
  '/expressions': ['Expressions', 'docs/expressions.md',
    'Accord expressions: operators and how they group, if, quantifiers, calls checked through contracts, blocks and let.'],
  '/effects': ['Effects and input', 'docs/effects.md',
    'Accord effects: effect lists, runtime declarations, capabilities and providers, and reading input with fold, through a machine or a step function.'],
  '/machines': ['Machines', 'docs/machines.md',
    'Accord machines: state, init, events, observers, invariants proved inductive, and machine examples.'],
  '/packages': ['Files and packages', 'docs/packages.md',
    'Accord files, folders and packages: what a package sees, accord.toml dependencies, and import.'],
  '/semantics': ['Semantics and limits', 'docs/semantics.md',
    'What an Accord proof relies on: size limits, what the solvers assume, where an obligation can stay undecided, and nesting limits.'],
  '/misreadings': ['Contracts that say less than they read', 'docs/misreadings.md',
    'Accord clauses that read as one promise and mean a weaker one: what each means, what to write instead and what the check reports.'],
  '/diff': ['Compare contracts', 'docs/diff.md',
    'Compare two versions of an Accord program with accord diff and see whether each contract became stronger or weaker.'],
  '/fmt': ['Format code', 'docs/fmt.md',
    'Format Accord files in one style with accord fmt: layout, --check, exit codes and what formatting does to proof hashes.'],
  '/lsp': ['Editor support', 'docs/lsp.md',
    'Use Accord in an editor with accord lsp: diagnostics, proofs on save, formatting, hover, navigation and setup for Neovim, Helix and VS Code.'],
  '/typescript': ['TypeScript', 'docs/typescript.md',
    'Build a checked Accord program as TypeScript modules that a project imports with no dependency.'],
  '/native': ['Native code', 'docs/native.md',
    'Build a checked Accord program as native code. Experimental and unstable until the first release.'],
  '/serve': ['Serve requests', 'docs/serve.md',
    'Serve HTTP requests over loopback with a checked Accord program: write a handler, bound concurrency and queues, and shut down cleanly.'],
  '/database': ['Use a database', 'docs/database.md',
    'Store values in a SQLite file and read them back from a checked Accord program: transactions, parameters, limits and errors.'],
  '/client': ['Browser client', 'docs/client.md',
    'An accessible browser client driven by verified Accord machines: what is proved, what is trusted, keyboard and focus rules, and how to test it.'],
  '/application': ['What an application proves', 'docs/application.md',
    'What is proved, tested and trusted in a whole Accord application, from the browser to the database, and what its proofs do not guarantee.'],
  '/safety-net': ['Command guard', 'docs/safety-net.md',
    'A verified coding-agent command guard ported from cc-safety-net: what is proved, what is tested, how to wire it into Claude Code and where it fails closed.'],
  '/receipt-json': ['Receipt JSON', 'docs/receipt-json.md',
    'The JSON receipt accord check --json writes: every field, obligation kinds and outcomes, typed witness values and stable diagnostic codes.'],
}
export const routes = Object.keys(pages)
// The sidebar labels the group that starts at each of these pages.
const groups = { '/docs': 'Learn', '/syntax': 'Language reference', '/diff': 'Tools' }
export const index = []
export const programs = []
// Links to repository files that no page renders, checked by the site tests.
export const repositoryLinks = []
const articles = new Map()
const plain = html => html.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim()
  .replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&')
const attribute = text => text.replaceAll('&', '&amp;').replaceAll('"', '&quot;')
  .replaceAll('<', '&lt;').replaceAll('>', '&gt;')
// Canonical and social links name the public site, wherever a copy runs.
export const origin = 'https://accord.sequel.com.mx'
const descriptions = {
  '/': 'Accord is a programming language that checks what your code promises for every allowed input and shows you the counterexamples it finds.',
  '/playground': 'Write Accord and check its contracts in your browser. ' +
    'The real checker runs on your code, with nothing precomputed and nothing sent anywhere.',
}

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
          if (!local) repositoryLinks.push([path, dest])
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
export const startup = read('start.js').replaceAll('\r\n', '\n')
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
  const nav = routes.map(key => (groups[key] ? `<strong>${groups[key]}</strong>` : '') +
    `<a href="${key}"${route === key ? ' aria-current="page"' : ''}>${pages[key][0]}</a>`).join('')
  const template = head + (article ? docs : route === '/' ? home : playground) + tail
  const title = route === '/' ? 'Accord · Prove what your code promises' : name + ' · Accord'
  return template.replaceAll('{{title}}', attribute(title))
    .replaceAll('{{description}}', attribute(descriptions[route] ?? pages[route][2]))
    .replaceAll('{{url}}', origin + route).replaceAll('{{origin}}', origin)
    .replace('{{mode}}', article ? 'docs' : name.toLowerCase())
    .replace('{{checker}}', browser ? 'browser' : 'local')
    .replace('{{where}}', browser ? ' in your browser' : '')
    .replace('{{help}}', browser ? 'a keyword or function' : 'a keyword')
    .replace('{{privacy}}', browser ? 'This is the Accord checker itself, compiled to WebAssembly with the Z3 and cvc5 solvers. ' +
      'It runs in your browser on the code you write: no result is precomputed, and your code is not sent anywhere.'
      : 'This local site checks your code with the Accord on your machine.')
    .replace('{{nav}}', nav).replace('{{outline}}', article?.outline.join('') ?? '')
    .replace('{{startup}}', () => startup)
    .replace('{{examples}}', () => JSON.stringify(programs).replaceAll('<', '\\u003c'))
    .replace('{{article}}', () => article?.html ?? '')
}
