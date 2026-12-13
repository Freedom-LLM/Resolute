const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')

const SAID = 'The daemon answered without the '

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
  }
}

function shown(file, props, answer) {
  const stub = daemon(answer)
  const module = harness.load(path.join(harness.src, file), {
    level: 'admin',
    globals: {
      window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, dispatchEvent() {}, localStorage: { getItem: () => null, setItem() {}, removeItem() {} }, location: { hash: '', pathname: '/', search: '' } },
      document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
      navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0' },
      Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl, TextEncoder,
    },
    imports: { react, 'react/jsx-runtime': jsx, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }), '../daemon': stub, './daemon': stub },
  })
  return mount(module.default, props)
}

const CASES = [
  ['components/Plugins.tsx', {}, 'plugins'],
  ['components/Skills.tsx', {}, 'skills'],
  ['components/Projects.tsx', { onOpenSession() {}, onNewSession: async () => {} }, 'projects'],
  ['components/Library.tsx', { onUse() {} }, 'prompts'],
  ['components/Automations.tsx', {}, 'automations'],
  ['components/Notes.tsx', { onDirty() {} }, 'notes'],
  ['components/Schedule.tsx', {}, 'events on these dates'],
  ['components/ChroniclePage.tsx', { session: 's_one', seq: null, onClose() {} }, 'steps of this session'],
  ['components/SessionGrants.tsx', { session: 's_one' }, 'grants'],
  ['components/Rail.tsx', { theme: 'dark', onToggleTheme() {}, themeUnkept: '', themeUnread: '', onRailInteract() {}, onOpenSettings() {}, onNewSession() {}, connection: 'connected', connectionWhy: null, session: null, onAttach() {}, attachFailed: null, onOpenChronicle() {}, onViewLog() {}, onRemoved() {}, chronicleOpen: false, onOpenPlugins() {}, pluginsOpen: false, onOpenSkills() {}, skillsOpen: false, onOpenProjects() {}, projectsOpen: false }, 'sessions'],
  ['components/ModelSelect.tsx', { chosen: '', onChoose() {} }, 'models'],
  ['components/SettingsProviders.tsx', {}, 'providers'],
  ['components/SettingsModels.tsx', { provider: '', label: '' }, 'models'],
  ['components/SettingsDevices.tsx', {}, 'approved devices'],
  ['components/SmartHomeDevices.tsx', {}, 'list of smart home devices'],
  ['components/ModeSelect.tsx', { session: 's_one', drivable: true }, 'modes'],
]

;(async () => {
  const wrong = []
  for (const [file, props, what] of CASES) {
    let text
    try {
      text = textOf(await shown(file, props, () => ({})).settle())
    } catch (err) {
      wrong.push(file + ' could not be drawn by this harness: ' + err.message)
      continue
    }
    if (!text.includes(SAID + what)) wrong.push(file + ': a reply with no ' + what + ' in it is drawn as if there were none: ' + text.slice(0, 240))
  }
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { level: 'admin', imports: { '../daemon': daemon(() => ({})) } })
  await fields.readRows(['display.theme']).then(
    rows => wrong.push('components/SettingsFields.ts: a reply with no settings in it is read as every setting unset: ' + JSON.stringify(rows)),
    err => { if (!err.message.includes(SAID + 'settings')) wrong.push('components/SettingsFields.ts: ' + err.message) },
  )
  const partial = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { level: 'admin', imports: { '../daemon': daemon(() => ({ settings: [{ key: 'display.theme', value: 'dark' }] })) } })
  await partial.readRows(['display.theme', 'display.follow_the_latest']).then(
    rows => wrong.push('components/SettingsFields.ts: a reply that leaves out a setting it was asked for reads that setting as unset: ' + JSON.stringify(rows)),
    err => { if (!err.message.includes('display.follow_the_latest')) wrong.push('components/SettingsFields.ts: the setting left out is not named: ' + err.message) },
  )
  assert.deepEqual(wrong, [], wrong.join('\n'))
  console.log('PASS missing: ' + (CASES.length + 2) + ' pages say the daemon answered without the list they asked for, instead of drawing an empty one')
})().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})
