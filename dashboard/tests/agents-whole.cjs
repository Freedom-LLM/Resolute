const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')
const sent = []
const SAID = 'The list of agents may be incomplete: the agents folder could not be read whole.'

function daemon(whole) {
  return {
    reply: async request => {
      sent.push(request)
      if (request.type === 'agents') return { agents: [{ name: 'scout', role: 'research' }], unreadable: [], whole, platforms: [{ agent: 'scout', platform: 'telegram', health: 'connected as @scout_bot' }] }
      if (request.type === 'modes') return { modes: [] }
      if (request.type === 'skills') return { skills: [] }
      return {}
    },
    watch: () => () => {},
  }
}

async function configurations(whole) {
  const module = harness.load(path.join(harness.src, 'components/SettingsConfigurations.tsx'), {
    level: 'admin',
    globals: { document: { documentElement: { style: { setProperty() {} } } }, window: { setTimeout: () => 0, clearTimeout: () => {} }, String, Array, JSON, Promise, Object, Number, Intl },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon(whole),
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {}, working: work => work() }) },
      './SettingsFields': { hasChanges: () => false, hasSecretChanges: () => false, inEffect: held => held, readRows: () => new Promise(() => {}), readSettings: () => new Promise(() => {}), writeSecrets: async () => {}, writeSettings: async () => {}, readLists: () => new Promise(() => {}), listChanged: () => false, writeList: async () => {}, waitsForRestart: () => false, onRestartWaits: () => () => {} },
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      './Switch': { default: () => null },
      './RestartNotice': { default: () => null },
      '../fontProbe': { availableFonts: names => names },
    },
  })
  return textOf(await mount(module.default, {}).settle())
}

async function main() {
  const settings = await configurations(false)
  assert.ok(settings.includes('scout: connected as @scout_bot'), 'the control failed: the platform channels are not shown: ' + settings.slice(0, 300))
  assert.ok(settings.includes(SAID), 'Settings shows the agents\' channels from a short list as if it were complete')
  assert.ok(!(await configurations(true)).includes(SAID), 'the control failed: a whole list is said to be incomplete in Settings')
  for (const request of sent.filter(request => request.type === 'agents').slice(0, 1)) console.log('SENT ' + JSON.stringify(request))
  console.log('PASS agents_whole: a list of agents read from a folder that could not be read whole is said to be possibly incomplete in Settings')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
