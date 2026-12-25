// The browser half of the file counter. What the page waits for, what it
// allows and where focus goes are decided by conformance/programs/file-counter-ui,
// built as ./state.js; this file moves those decisions to and from the page.
import {
  cancel, canCancel, cancelLabel, canSubmit, chooseFile, finishFailure, finishSuccess, focusAfter,
  initial, initialHistory, isBusy, isCurrent, isEmpty, recordSaved, selectRow, statusSummary,
  submit, submitLabel, sync,
} from './state.js'

/** The most rows the `History` machine holds. */
const MAX_ROWS = 50

const element = id => document.getElementById(id)
const runner = element('runner-region')
const fileInput = element('job-file')
const fileHint = element('file-hint')
const submitButton = element('btn-submit')
const cancelButton = element('btn-cancel')
const statusLive = element('status-live')
const errorLive = element('error-live')
const historyHeading = element('history-heading')
const historyEmpty = element('history-empty')
const historyList = element('history-list')
const details = element('details-region')
const detailsHeading = element('details-heading')
const detailsBody = element('details-body')

let submission = initial()
let history = initialHistory(0)
/** The saved results, newest first: one for each row `history` counts. */
let rows = []
/** Counts the times `rows` changed, so an older list never replaces it. */
let revision = 0
/** The file the next job sends. */
let chosen
/** Names the job to the server, which stores one result for each key. A job
 * that failed keeps its key: its result may be saved and only the answer lost,
 * and submitting it again then gets that result rather than a second one. */
let pendingJobKey
/** Ends the request of the job the page waits for. */
let controller
const buttons = new Map()
const log = []

/** Gives `event` to the submission machine. */
function submissionEvent(event, ...args) {
  submission = event(submission, ...args)
  log.push({ machine: 'Submission', event: event.name, args, state: submission })
}

/** Gives `event` to the history machine. */
function historyEvent(event, ...args) {
  history = event(history, ...args)
  log.push({ machine: 'History', event: event.name, args, state: history })
}

const plural = (count, noun) => `${count} ${noun}${count === 1 ? '' : 's'}`
const jobMessage = text => `Job #${submission.job}: ${text}`

/** Whether the focus is the runner's to move: inside it, or nowhere. */
function focusInRunner() {
  const active = document.activeElement
  return active === null || active === document.body || runner.contains(active)
}

function moveFocus(target) {
  if (target === 'submit_button') submitButton.focus()
  if (target === 'details_heading') detailsHeading.focus()
}

function hint() {
  if (submission.phase === 'empty') return statusSummary('empty')
  if (isBusy(submission)) return 'Wait for this job, or cancel it.'
  if (!canSubmit(submission)) return 'Reload the page to submit more jobs.'
  return submission.phase === 'ready' ? 'Submit this file, or choose another.' : 'Submit again, or choose another file.'
}

/** Shows the submission with `status` and `error` as its messages. The region
 * stops being busy first: a busy region's changes may go unannounced. */
function renderRunner(status, error = '') {
  runner.setAttribute('aria-busy', String(isBusy(submission)))
  submitButton.setAttribute('aria-disabled', String(!canSubmit(submission)))
  cancelButton.setAttribute('aria-disabled', String(!canCancel(submission)))
  fileHint.textContent = hint()
  statusLive.textContent = status
  errorLive.textContent = error
}

function rowButton(row) {
  const button = document.createElement('button')
  button.type = 'button'
  // <bdi> keeps a right-to-left file name from reordering what surrounds it.
  const name = document.createElement('bdi')
  name.textContent = row.filename
  button.append(`Job #${row.id}, `, name, `, ${plural(row.lines, 'line')}, ${plural(row.words, 'word')}, ${plural(row.bytes, 'byte')}`)
  button.addEventListener('click', () => {
    historyEvent(selectRow, rows.findIndex(({ id }) => id === row.id))
    renderHistory()
  })
  return button
}

/** Shows `rows` and the selected one's details. A row that stays keeps its
 * element, so it keeps the focus. */
function renderHistory() {
  const kept = new Set(rows.map(row => row.id))
  let focusLost = false
  for (const [id, button] of buttons) {
    if (kept.has(id)) continue
    focusLost ||= button === document.activeElement
    button.parentElement.remove()
    buttons.delete(id)
  }
  let next = historyList.firstElementChild
  rows.forEach((row, index) => {
    if (!buttons.has(row.id)) {
      const button = rowButton(row)
      const item = document.createElement('li')
      item.append(button)
      buttons.set(row.id, button)
      historyList.insertBefore(item, next)
    } else if (buttons.get(row.id).parentElement === next) {
      next = next.nextElementSibling
    } else {
      historyList.insertBefore(buttons.get(row.id).parentElement, next)
    }
    buttons.get(row.id).setAttribute('aria-current', String(index === history.selected))
  })
  historyEmpty.hidden = !isEmpty(history)
  if (focusLost) focusCurrentRow()
  renderDetails(rows[history.selected])
}

function renderDetails(row) {
  if (!row) {
    detailsBody.textContent = 'No job selected.'
    return
  }
  const list = document.createElement('dl')
  const facts = [['Job', `#${row.id}`], ['File', row.filename], ['Lines', row.lines], ['Words', row.words], ['Characters', row.chars], ['Bytes', row.bytes]]
  for (const [name, value] of facts) {
    const pair = document.createElement('div')
    const term = document.createElement('dt')
    const data = document.createElement('dd')
    term.textContent = name
    data.textContent = value
    data.dir = 'auto'
    pair.append(term, data)
    list.append(pair)
  }
  detailsBody.replaceChildren(list)
}

function focusCurrentRow() {
  (buttons.get(rows[history.selected]?.id) ?? historyHeading).focus()
}

const isRow = row => typeof row?.filename === 'string'
  && ['id', 'lines', 'words', 'chars', 'bytes'].every(name => Number.isSafeInteger(row[name]) && row[name] >= 0)

/** Sends a request to the API and gives the JSON it answers with. Throws an
 * `Error` whose message says what went wrong, or the abort. */
async function api(options = {}) {
  let response, body
  try {
    response = await fetch('/api/jobs', {
      ...options,
      headers: { 'X-Accord-Client': '1', ...options.headers },
      mode: 'same-origin',
      cache: 'no-store',
    })
    body = await response.json().catch(error => {
      if (error.name === 'AbortError') throw error
    })
  } catch (error) {
    if (error.name === 'AbortError') throw error
    throw new Error('The request did not reach the local server.', { cause: error })
  }
  if (!response.ok) {
    throw new Error(typeof body?.error === 'string' ? body.error : `The server answered ${response.status}.`)
  }
  return body
}

/** Replaces the history with the server's. The selected result stays selected
 * when a newer one has moved its row. After a failure this only looks for a
 * result saved without its answer: it says nothing when there is none. */
async function loadHistory({ afterFailure = false } = {}) {
  const asked = revision
  let loaded
  try {
    loaded = (await api())?.rows
    if (!Array.isArray(loaded) || !loaded.every(isRow)) throw new Error('The server sent an invalid list.')
  } catch (error) {
    if (!afterFailure && !errorLive.textContent) errorLive.textContent = `Saved results could not be loaded. ${error.message}`
    return
  }
  // A result was saved while the list was on its way, so it may lack it.
  if (asked !== revision) return loadHistory({ afterFailure })
  if (afterFailure && loaded.length === rows.length && loaded.every(({ id }, index) => id === rows[index].id)) return
  const selected = rows[history.selected]?.id
  rows = loaded.slice(0, MAX_ROWS)
  revision++
  historyEvent(sync, rows.length)
  const moved = rows.findIndex(row => row.id === selected)
  if (moved >= 0 && moved !== history.selected) historyEvent(selectRow, moved)
  renderHistory()
}

function choose() {
  const [file] = fileInput.files
  if (!file) return
  chosen = file
  pendingJobKey = undefined
  // A job under way already has its file; this one is for the next.
  if (isBusy(submission)) return
  submissionEvent(chooseFile)
  renderRunner(statusSummary(submission.phase))
}

async function submitJob() {
  if (!canSubmit(submission) || !chosen) return
  submissionEvent(submit)
  pendingJobKey ??= crypto.randomUUID()
  const { job } = submission
  const { signal } = controller = new AbortController()
  renderRunner(jobMessage(statusSummary(submission.phase)))
  try {
    const row = await api({
      method: 'POST',
      headers: {
        'Content-Type': 'application/octet-stream',
        'X-Accord-Job-Key': pendingJobKey,
        'X-Accord-Filename': encodeURIComponent(chosen.name.toWellFormed()),
      },
      body: chosen,
      signal,
    })
    if (!isRow(row)) throw new Error('The server sent an invalid result.')
    succeed(job, row)
  } catch (error) {
    if (error.name !== 'AbortError') fail(job, error.message)
  }
}

function succeed(job, row) {
  if (!isCurrent(submission, job)) return
  const target = focusAfter('succeeded', focusInRunner())
  submissionEvent(finishSuccess, job)
  pendingJobKey = undefined
  rows = [row, ...rows.filter(({ id }) => id !== row.id)].slice(0, MAX_ROWS)
  revision++
  historyEvent(recordSaved)
  // A list loaded meanwhile may have held this result already.
  if (history.rows !== rows.length) historyEvent(sync, rows.length)
  // Moving the focus is announced; a message at once would cut it short.
  renderRunner(target === 'stay' ? jobMessage(statusSummary(submission.phase)) : '')
  renderHistory()
  // Someone reading older rows keeps their place.
  if (!historyList.contains(document.activeElement)) historyList.scrollTop = 0
  moveFocus(target)
}

function fail(job, reason) {
  if (!isCurrent(submission, job)) return
  const target = focusAfter('failed', focusInRunner())
  submissionEvent(finishFailure, job)
  renderRunner('', jobMessage(`Count failed — ${reason}`))
  moveFocus(target)
  loadHistory({ afterFailure: true })
}

function cancelJob() {
  if (!canCancel(submission)) return
  const target = focusAfter('cancelled', focusInRunner())
  submissionEvent(cancel)
  pendingJobKey = undefined
  controller.abort()
  renderRunner(jobMessage(statusSummary(submission.phase)))
  moveFocus(target)
  loadHistory()
}

submitButton.addEventListener('click', event => {
  if (submitButton.getAttribute('aria-disabled') === 'true') return event.preventDefault()
  submitJob()
})
cancelButton.addEventListener('click', event => {
  // The second click of a double click may land on a job just submitted.
  if (cancelButton.getAttribute('aria-disabled') === 'true' || event.detail > 1) return event.preventDefault()
  cancelJob()
})
for (const button of [submitButton, cancelButton]) {
  // A held Enter clicks again and again, also after the focus has moved.
  button.addEventListener('keydown', event => {
    if (event.repeat) event.preventDefault()
  })
}

fileInput.addEventListener('change', choose)
fileInput.addEventListener('cancel', () => fileInput.focus())

document.addEventListener('keydown', event => {
  if (event.key !== 'Escape' || event.repeat || event.defaultPrevented) return
  if (isBusy(submission) && runner.contains(document.activeElement)) {
    event.preventDefault()
    cancelJob()
  } else if (details.contains(document.activeElement)) {
    event.preventDefault()
    focusCurrentRow()
  }
})

/** What the machines have done, for tests: their states and each event given
 * to them, in order, with the state it led to. */
Object.defineProperty(window, '__accordUiState', {
  value: () => structuredClone({ submission, history, log }),
})

submitButton.textContent = submitLabel()
cancelButton.textContent = cancelLabel()
renderRunner('')
// Some browsers keep the chosen file when the page reloads.
choose()
loadHistory()
