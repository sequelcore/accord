const choices = document.querySelectorAll('.choices button')
for (const choice of choices) {
  choice.onclick = () => {
    for (const button of choices) {
      button.setAttribute('aria-pressed', String(button === choice))
      document.getElementById(button.getAttribute('aria-controls')).hidden = button !== choice
    }
  }
}
const matrix = document.querySelector('.matrix')
for (let i = 0; i < 68; i++) {
  const cell = document.createElement('i')
  if (i >= 65) cell.className = 'miss'
  matrix.append(cell)
}
