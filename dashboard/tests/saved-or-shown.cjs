const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, button, mount } = require('./render.cjs')

const globals = { Number, String, Array, Math, Object, Promise, Error, JSON, Map, Set, Date }

const SAVED = {
  id: 7, name: 'Morning digest', icon: 'spark', description: 'What changed overnight', cron: '0 9 * * *', reading: 'Every day at 09:00',
  nextFires: [], instructions: 'Summarize what changed overnight.', color: '', mode: '', notify: 'dashboard', destination: '', enabled: true,
}

function editor() {
  const sent = []
  const schedule = harness.load(path.join(harness.src, 'components/schedule.ts'), { level: 'admin', globals })
  const module = harness.load(path.join(harness.src, 'components/AutomationEditor.tsx'), {
    level: 'admin',
    globals: { ...globals, window: { setTimeout, clearTimeout } },
    imports: {
      react, 'react/jsx-runtime': jsx, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }),
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      './PromptIcons': { ICON_GROUPS: [], PROMPT_ICONS: [{ id: 'spark' }], PromptGlyph: 'glyph' },
      './PromptColors': { PROMPT_COLORS: [], normalizeHex: () => null, tileStyle: () => ({}) },
      './Switch': { default: 'switch' }, './ConfirmAction': { default: 'confirm' },
      './schedule': schedule,
      '../daemon': { reply: async request => { sent.push(request); return {} }, store: () => new Promise(() => {}) },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const mounted = mount(module.default, { automation: SAVED, onSave: async () => {}, onCancel() {} })
  return { sent, settle: mounted.settle }
}

async function runsthesaved() {
  const shown = editor()
  let tree = await shown.settle()
  const said = () => nodes(tree).some(node => node.props?.role === 'status' && /Run it now runs the saved automation/.test(textOf(node)))
  assert.notEqual(button(tree, 'Run it now').props.disabled, true, 'control: Run it now is disabled on an automation with no changes')
  assert.ok(!said(), 'control: an unchanged automation is told to save first')
  nodes(tree).find(node => node.type === 'textarea' && node.props.id === 'au-instructions').props.onChange({ target: { value: 'Summarize only the failures.' } })
  tree = await shown.settle()
  assert.equal(button(tree, 'Run it now').props.disabled, true, 'Run it now would run the saved automation while the edits on screen are not saved')
  assert.ok(said(), 'Run it now is held back for unsaved edits and nothing says why')
  console.log('PASS runsthesaved: Run it now is offered only when what is on screen is what is saved, and says so otherwise')
}

function backups(status) {
  const sent = []
  let enabled = status.enabled
  const module = harness.load(path.join(harness.src, 'components/SettingsBackups.tsx'), {
    level: 'admin',
    globals: { window: {}, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': {
        watch: () => () => {},
        reply: async request => {
          sent.push(request)
          if (request.type === 'backup.status') return { enabled, space_used: 1, notice: '' }
          if (request.type === 'settings') return { settings: [{ key: 'backup.days', value: ['every'] }, { key: 'backup.folder', value: '/copies' }] }
          if (request.type === 'backup.configure') { enabled = request.enabled; return { saved: true } }
          if (request.type === 'backup.now') return { snapshot: 'snapshot.bin', notice: '' }
          return {}
        },
      },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const mounted = mount(module.default, {})
  return { sent, settle: mounted.settle }
}

function field(tree, label) {
  const row = nodes(tree).find(node => node.type === 'label' && textOf(node).startsWith(label))
  return nodes(row).find(node => node.type === 'input')
}

async function backsupthesaved() {
  const said = (tree, words) => nodes(tree).some(node => node.props?.role === 'status' && textOf(node).includes(words))
  const off = backups({ enabled: false })
  let tree = await off.settle()
  assert.equal(button(tree, 'Back up now').props.disabled, true, 'the control failed: Back up now is offered with backups off')
  assert.ok(said(tree, 'Backups are off'), 'Back up now is disabled with backups off and nothing says why')
  field(tree, 'Enable backups').props.onChange({ target: { checked: true } })
  tree = await off.settle()
  assert.equal(button(tree, 'Back up now').props.disabled, true, 'Ticking Enable backups without saving offers Back up now, which runs with the saved settings')
  const on = backups({ enabled: true })
  tree = await on.settle()
  assert.notEqual(button(tree, 'Back up now').props.disabled, true, 'control: Back up now is held back with backups on and nothing changed')
  field(tree, 'Backup folder').props.onChange({ target: { value: '/elsewhere' } })
  tree = await on.settle()
  assert.equal(button(tree, 'Back up now').props.disabled, true, 'Back up now is offered while the folder on screen is not the saved one it would use')
  assert.ok(said(tree, 'uses the saved settings'), 'Back up now is held back for unsaved edits and nothing says why')
  console.log('PASS backsupthesaved: Back up now follows the saved settings, and says why when backups are off or the form is not saved')
}

const cases = { runsthesaved, backsupthesaved }
Promise.resolve().then(async () => { for (const name of process.argv[2] ? [process.argv[2]] : Object.keys(cases)) await cases[name]() }).catch(error => { console.error(error); process.exitCode = 1 })
