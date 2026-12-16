const $ = selector => document.querySelector(selector)

// Move the existing controls so the picker, live region and editor keep
// their state when the viewport changes.
function setupLayout(picker) {
  const phone = matchMedia('(max-width: 560px)')
  const more = $('.more')
  const trigger = more.querySelector('summary')
  const result = $('.result')
  const guide = $('#guide')
  function layout() {
    more.open = false
    const actions = [$('#share'), $('#reset')]
    if (phone.matches) {
      $('.more div').append(...actions)
      $('.panes').prepend($('.verdict'))
    } else {
      $('#check').before(...actions)
      result.prepend($('.verdict'))
    }
    placeGuide()
  }
  function placeGuide() {
    const option = picker.selectedOptions[0]
    if (phone.matches && !option.hasAttribute('data-challenge') && option.value !== 'shared') {
      $('.howto summary').after(guide)
    } else {
      $('.toolbar').after(guide)
    }
  }
  layout()
  phone.addEventListener('change', layout)
  more.addEventListener('keydown', event => {
    if (event.key === 'Escape' && more.open) {
      more.open = false
      trigger.focus()
    }
  })
  document.addEventListener('click', event => {
    if (!more.open || trigger.contains(event.target)) return
    if (more.contains(event.target)) trigger.focus({ preventScroll: true })
    more.open = false
  })
  more.addEventListener('focusout', event => {
    if (event.relatedTarget && !more.contains(event.relatedTarget)) more.open = false
  })
  $('#details').onclick = () => {
    result.focus({ preventScroll: true })
    result.scrollIntoView({ block: 'start' })
  }
  return placeGuide
}

async function openPlayground() {
  window.addEventListener('hashchange', () => location.reload())
  const picker = $('#program')
  const status = $('#status')
  const shared = new URLSearchParams(location.hash.slice(1)).get('src')
  const id = new URLSearchParams(location.search).get('example') ?? picker.dataset.fault
  const examples = JSON.parse($('#examples').textContent)
  const sharedHash = location.hash
  const sources = new Map([['new', examples[picker.dataset.starter] ?? '']])
  for (const option of picker.options) {
    if (option.value !== 'new') sources.set(option.value, examples[option.value])
  }
  let selected = shared === null ? id : 'shared'
  if (!sources.has(selected)) {
    const source = shared ?? (/^\d+$/.test(id) && examples[id])
    if (!source || new TextEncoder().encode(source).length > 16384) {
      status.textContent = 'Invalid program. Open an example from the reference.'
      return
    }
    const option = new Option(shared !== null ? 'Shared program' : 'Reference example', selected)
    option.dataset.hint = shared !== null ? 'Review this program before selecting Check.' : 'Edit this example from the Accord reference.'
    picker.add(option)
    sources.set(selected, source)
  }
  picker.value = selected
  $('#guide').textContent = picker.selectedOptions[0].dataset.hint
  const placeGuide = setupLayout(picker)
  const preview = document.createElement('pre')
  preview.textContent = sources.get(selected)
  $('#source').append(preview)
  status.textContent = shared === null ? 'Loading editor…' : 'Review shared code before checking.'
  const { start } = await import('/playground.js')
  start(sources, selected, sharedHash, placeGuide)
  preview.remove()
  $('#share').disabled = $('#reset').disabled = false
}
openPlayground().catch(() => { $('#status').textContent = 'Could not open the editor. Reload to retry.' })
