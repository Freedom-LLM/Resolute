const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const fs = require('node:fs')
const { react, jsx, classed, nodes, textOf, mount } = require('./render.cjs')

const empty = name => ({ default: { [name]: () => null }[name] })

function daemon(answer) {
  const real = harness.placeholders(path.join(harness.src, 'daemon.ts'))
  return {
    ...real,
    DaemonError: class DaemonError extends Error {},
    reply: async request => answer(request),
    store: async (which, action) => answer({ type: 'store', store: which, action }),
    ok: async () => {},
    call: async () => [],
    watch: () => () => {},
    authorized: () => true,
    thisDevice: () => '',
    devices: async () => answer({ type: 'devices' }),
    writtenHere: () => false,
    repliesSettled: async () => undefined,
  }
}

const GLOBALS = {
  window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, dispatchEvent() {}, localStorage: { getItem: () => null, setItem() {}, removeItem() {} }, location: { hash: '', pathname: '/', search: '' } },
  document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
  navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0' },
  Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl, TextEncoder,
}

function shown(file, props, answer, extra = {}) {
  const stub = daemon(answer)
  const module = harness.load(path.join(harness.src, file), {
    level: 'admin',
    globals: GLOBALS,
    imports: {
      react, 'react/jsx-runtime': jsx,
      './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }),
      '../daemon': stub, './daemon': stub,
      ...extra,
    },
  })
  return mount(module.default, props)
}

const SETTINGS_SECTIONS = {
  './SettingsBackups': empty('SettingsBackups'), './SettingsUpdates': empty('SettingsUpdates'),
  './SettingsGeneral': empty('SettingsGeneral'),
  './SettingsLimits': empty('SettingsLimits'), './SettingsIdentity': empty('SettingsIdentity'),
  './SmartHomeDevices': empty('SmartHomeDevices'), './SettingsUserPassword': empty('SettingsUserPassword'),
  './SettingsDevices': empty('SettingsDevices'), './SettingsAgents': empty('SettingsAgents'), './SettingsMcp': empty('SettingsMcp'),
  './SettingsConfigurations': empty('SettingsConfigurations'), './SettingsProviders': empty('SettingsProviders'),
  './CouldNotRead': { CouldNotRead: () => null }, './Reading': { Reading: () => null },
  './RestartNotice': empty('RestartNotice'),
}

const cases = {
  settingsnamedonce: async () => {
    const tree = await shown('components/SettingsPanel.tsx', { onDirty() {}, onSave() {}, onCancel() {} }, () => ({}), SETTINGS_SECTIONS).settle()
    const items = classed(tree, 'settings__item')
    assert.ok(items.length >= 8, 'the control failed: the Settings section list is not drawn: ' + items.length)
    const labels = classed(tree, 'settings__groupLabel').map(textOf)
    assert.deepEqual(labels, [], 'Settings names itself twice, once in the overlay title and again above its only section list: ' + JSON.stringify(labels))
    console.log('PASS settingsnamedonce: Settings with a single section list does not repeat its own name above it')
  },
  formcolumn: async () => {
    const dir = path.join(harness.src, 'components')
    const sections = fs.readdirSync(dir).filter(name => /^Settings.*\.tsx$/.test(name)).flatMap(name => (fs.readFileSync(path.join(dir, name), 'utf8').match(/<section\b[^>]*>/g) || []).map(tag => [name, tag]))
    assert.ok(sections.length >= 10, 'the control failed: the Settings sections were not read from the sources: ' + sections.length)
    const outside = sections.filter(([, tag]) => !/className="fields[ "]/.test(tag))
    assert.deepEqual(outside, [], 'a Settings section is drawn outside the 720 px form column every other section keeps, so its rows stretch the whole panel: ' + JSON.stringify(outside))
    console.log('PASS formcolumn: every Settings section keeps the form column (' + sections.length + ' sections)')
  },
  skillkeys: async () => {
    const skill = { name: 'tide', description: '', when_to_use: '', shipped: false, lives: '/home/someone/.resolute/skills/tide', used_by: [], notes: ['Read twice.', 'Read twice.'] }
    const made = []
    const keeping = { ...jsx, jsx: (type, props, key) => { made.push({ type, props, key }); return jsx.jsx(type, props, key) }, jsxs: (type, props, key) => { made.push({ type, props, key }); return jsx.jsxs(type, props, key) } }
    const tree = await shown('components/Skills.tsx', {}, request => (request.type === 'skills' ? { skills: [skill], not_loaded: ['A skill folder could not be read.', 'A skill folder could not be read.'], directory: '/home/someone/.resolute/skills' } : {}), { 'react/jsx-runtime': keeping }).settle()
    assert.equal(nodes(tree).filter(node => textOf(node) === 'Read twice.' && node.type === 'p').length, 2, 'the control failed: the two notes are not both drawn')
    const keysOf = test => [...new Set(made.filter(test).map(one => one.key))]
    const noteKeys = made.filter(one => one.type === 'p' && one.props && one.props.children === 'Read twice.').map(one => one.key)
    assert.ok(noteKeys.length >= 2, 'the control failed: the notes were not seen being made: ' + noteKeys.length)
    assert.equal(keysOf(one => one.type === 'p' && one.props && one.props.children === 'Read twice.').length, 2, 'two notes with the same words share a React key, so React may drop or reorder one: ' + JSON.stringify(noteKeys))
    const faultKeys = keysOf(one => one.type === 'div' && one.props && one.props.className === 'plugs__row plugs__row--off')
    assert.equal(faultKeys.length, 2, 'two skills that need attention for the same reason share a React key: ' + JSON.stringify(faultKeys))
    console.log('PASS skillkeys: notes and faults with the same words keep distinct React keys')
  },
}

Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
