// Apply the saved palette before the stylesheet paints the next page.
const root = document.documentElement
try {
  if (localStorage.getItem('accord-theme') === 'paper') root.dataset.theme = 'paper'
} catch {
  // Storage can be disabled. Switching still works on this page.
}

document.addEventListener('DOMContentLoaded', () => {
  const button = document.querySelector('#theme')
  function label() {
    const next = root.dataset.theme === 'paper' ? 'Dark Ink' : 'Light Paper'
    button.setAttribute('aria-label', 'Switch to ' + next)
    button.title = 'Switch to ' + next
  }
  label()
  button.onclick = () => {
    root.dataset.theme = root.dataset.theme === 'paper' ? 'ink' : 'paper'
    label()
    window.dispatchEvent(new Event('themechange'))
    try {
      localStorage.setItem('accord-theme', root.dataset.theme)
    } catch {
      // The current selection lasts until navigation.
    }
  }
})
