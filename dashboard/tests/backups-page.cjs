const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, button, mount } = require('./render.cjs')

function backupPage(refuse = null, refuseNow = null, skipped = null, refreshFailure = null) {
  const sent = []
  let enabled = false
  let stored = false
  const module = harness.load(path.join(harness.src, 'components/SettingsBackups.tsx'), {
    level: 'admin',
    globals: { window: {}, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': {
        watch: () => () => {},
        reply: async request => {
          sent.push(request)
          if (request.type === 'backup.status' && stored && refreshFailure) throw new Error(refreshFailure)
          if (request.type === 'backup.status') return { enabled, space_used: 1234, notice: 'Backup skipped: too little free space.' }
          if (request.type === 'settings') return { settings: [{ key: 'backup.days', value: [] }, { key: 'backup.folder', value: '/copies' }] }
          if (request.type === 'backup.configure') {
            if (refuse) throw new Error(refuse)
            enabled = request.enabled
            stored = true
            return { saved: true }
          }
          if (request.type === 'backup.now') {
            if (refuseNow) throw new Error(refuseNow)
            return { enabled, snapshot: skipped ? null : 'snapshot.bin', new_bytes: 12, notice: skipped ?? '' }
          }
          return {}
        },
      },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const mounted = mount(module.default, {})
  return { sent, settle: mounted.settle }
}
function input(tree, label) {
  const row = nodes(tree).find(node => node.type === 'label' && textOf(node).startsWith(label))
  assert.ok(row, `Missing label ${label}`)
  const field = nodes(row).find(node => node.type === 'input')
  assert.ok(field, `Missing input ${label}`)
  return field
}
async function saveBackup(refuse) {
  const page = backupPage(refuse)
  let tree = await page.settle()
  assert.match(textOf(tree), /1,234 bytes/, 'space used was not shown')
  assert.match(textOf(tree), /too little free space/, 'a skip notice was not shown')
  input(tree, 'Enable backups').props.onChange({ target: { checked: true } })
  input(tree, 'User password').props.onChange({ target: { value: 'correct horse battery' } })
  tree = await page.settle()
  button(tree, 'Save backup settings').props.onClick()
  tree = await page.settle()
  const request = page.sent.find(request => request.type === 'backup.configure')
  assert.ok(request, 'save did not reach backup.configure')
  assert.equal(request.password, 'correct horse battery')
  assert.equal(request.enabled, true)
  assert.deepEqual(Array.from(request.days), [], 'no selected days became every day')
  assert.equal(input(tree, 'User password').props.value, '', 'password remained on screen')
  if (refuse) assert.ok(textOf(tree).includes(refuse), 'password refusal was hidden')
  else {
    assert.match(textOf(tree), /Backup settings saved/)
    button(tree, 'Back up now').props.onClick()
    tree = await page.settle()
    assert.ok(page.sent.some(request => request.type === 'backup.now'))
    assert.match(textOf(tree), /A backup was made\./, 'Back up now finished and the page said nothing of it, so whether a backup was made is not told')
  }
  if (refuse) {
    const alert = nodes(tree).find(node => node.props?.role === 'alert')
    assert.ok(alert && textOf(alert).includes(refuse), 'a refusal is read out as a passing status, not an alert')
  }
}

async function backUpNowRefused() {
  const refusal = 'The backup folder /copies is not mounted.'
  const page = backupPage(null, refusal)
  let tree = await page.settle()
  input(tree, 'Enable backups').props.onChange({ target: { checked: true } })
  input(tree, 'User password').props.onChange({ target: { value: 'correct horse battery' } })
  tree = await page.settle()
  button(tree, 'Save backup settings').props.onClick()
  tree = await page.settle()
  button(tree, 'Back up now').props.onClick()
  tree = await page.settle()
  const alert = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(alert && textOf(alert).includes(refusal), 'a Back up now the daemon refused is not said as an alert in its words')
  assert.doesNotMatch(textOf(tree), /A backup was made/, 'a refused backup is said to have been made')
  assert.equal(button(tree, 'Back up now').props.disabled, false, 'Back up now stays disabled after a refusal')
}
async function skippedBackupIsNotMade() {
  const skipped = 'Backup skipped: the backup drive has too little free space.'
  const page = backupPage(null, null, skipped)
  let tree = await page.settle()
  input(tree, 'Enable backups').props.onChange({ target: { checked: true } })
  input(tree, 'User password').props.onChange({ target: { value: 'correct horse battery' } })
  tree = await page.settle()
  button(tree, 'Save backup settings').props.onClick()
  tree = await page.settle()
  button(tree, 'Back up now').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(request => request.type === 'backup.now'))
  assert.ok(textOf(tree).includes(skipped), 'the skipped backup outcome was replaced by the stale status notice')
  assert.doesNotMatch(textOf(tree), /A backup was made/, 'the daemon made no snapshot and the page reported a backup was made')
}
async function aSavedBackupConfigurationKeepsTheRereadFailure() {
  const failure = 'The backup status file could not be read.'
  const page = backupPage(null, null, null, failure)
  let tree = await page.settle()
  input(tree, 'User password').props.onChange({ target: { value: 'correct horse battery' } })
  tree = await page.settle()
  button(tree, 'Save backup settings').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(request => request.type === 'backup.configure'))
  assert.ok(textOf(tree).includes(failure), 'the status reread refusal was overwritten by the saved notice')
  assert.match(textOf(tree), /Backup settings saved/, 'a saved configuration was reported as not saved')
}
async function aMadeBackupKeepsTheRereadFailure() {
  const failure = 'The backup status file could not be read.'
  const page = backupPage(null, null, null, failure)
  let tree = await page.settle()
  input(tree, 'Enable backups').props.onChange({ target: { checked: true } })
  input(tree, 'User password').props.onChange({ target: { value: 'correct horse battery' } })
  tree = await page.settle()
  button(tree, 'Save backup settings').props.onClick()
  tree = await page.settle()
  button(tree, 'Back up now').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(request => request.type === 'backup.now'))
  assert.ok(textOf(tree).includes(failure), 'the status reread refusal was overwritten by the made notice')
  assert.match(textOf(tree), /A backup was made/, 'a completed backup was reported as not made')
}
async function main() {
  if (process.argv[2] === 'reread') { await aSavedBackupConfigurationKeepsTheRereadFailure(); return }
  await aSavedBackupConfigurationKeepsTheRereadFailure()
  await aMadeBackupKeepsTheRereadFailure()
  await skippedBackupIsNotMade()
  await saveBackup(null)
  console.log('PASS backup page sends the password and exact days, shows space and skip notices, and invokes backup now')
  await saveBackup('That is not the administrator password.')
  console.log('PASS backup page displays a password refusal and clears the entered password')
  await backUpNowRefused()
  console.log('PASS backup page says a backup was made, and says a refused one as an alert in the daemon\'s words with the button usable again')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
