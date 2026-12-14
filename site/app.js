const $ = selector => document.querySelector(selector)
const dialog = $('dialog')
const input = $('input')
let entries

function search() {
  const query = input.value.toLowerCase().trim()
  const results = $('#matches')
  results.replaceChildren()
  results.scrollTop = 0
  const matches = entries.filter(row => row.text.toLowerCase().includes(query) ||
    row.name.toLowerCase().includes(query))
  matches.sort((a, b) => Number(b.title.toLowerCase().includes(query)) -
    Number(a.title.toLowerCase().includes(query)))
  for (const row of matches.slice(0, 25)) {
    const link = document.createElement('a')
    link.href = row.href
    const category = document.createElement('small')
    category.textContent = row.name
    link.append(row.title, category)
    link.onclick = () => dialog.close()
    results.append(link)
  }
  if (!matches.length) results.textContent = 'No matches. Try a keyword like “requires”.'
}

$('#search').onclick = async () => {
  dialog.showModal()
  input.select()
  try {
    entries ??= await (await fetch('/search.json')).json()
    search()
  } catch {
    $('#matches').textContent = 'Search unavailable. Reopen search to retry.'
  }
}
input.oninput = () => { if (entries) search() }
dialog.addEventListener('keydown', event => {
  if (!['ArrowDown', 'ArrowUp'].includes(event.key)) return
  const links = [...dialog.querySelectorAll('#matches a')]
  if (!links.length) return
  event.preventDefault()
  const current = links.indexOf(document.activeElement)
  if (event.key === 'ArrowDown') (links[current + 1] ?? input).focus()
  else (current === -1 ? links.at(-1) : links[current - 1] ?? input).focus()
})
input.onkeydown = event => {
  if (event.key === 'Escape') {
    event.preventDefault()
    dialog.close()
  }
  if (event.key === 'Enter') {
    event.preventDefault()
    $('#matches a')?.click()
  }
}
document.onkeydown = event => {
  if (event.key === '/' && !dialog.open && !event.target.isContentEditable &&
      !event.ctrlKey && !event.metaKey && !event.altKey) {
    event.preventDefault()
    $('#search').click()
  }
}
for (const link of document.querySelectorAll('header nav a')) {
  if (link.pathname === location.pathname || (link.pathname === '/docs' && document.body.classList.contains('docs'))) {
    link.setAttribute('aria-current', link.pathname === location.pathname ? 'page' : 'true')
  }
}

if (document.body.classList.contains('home')) import('./knot.js')
if (document.body.classList.contains('docs')) {
  const active = $('.chapters [aria-current]')
  const chapters = $('.chapters')
  if (chapters.scrollWidth > chapters.clientWidth) chapters.scrollLeft = active.offsetLeft - 36
  const links = [...document.querySelectorAll('.outline a')]
  const headings = links.map(link => document.getElementById(link.hash.slice(1)))
  function updateOutline() {
    const index = headings.findLastIndex(heading => heading && heading.getBoundingClientRect().top <= 115)
    const previous = $('.outline [aria-current]')
    if (previous === links[index]) return
    previous?.removeAttribute('aria-current')
    links[index]?.setAttribute('aria-current', 'location')
  }
  document.addEventListener('scroll', updateOutline, { passive: true })
  updateOutline()
}
if (document.body.classList.contains('home')) import('./lesson.js')
if (document.body.classList.contains('playground')) import('./playground.js')
