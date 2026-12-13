const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')

async function shown(lists) {
  const settings = harness.load(path.join(harness.src, 'components/SettingsConfigurations.tsx'), {
    level: 'admin',
    globals: { document: { documentElement: { style: { setProperty() {} } } }, window: { setTimeout: () => 0, clearTimeout: () => {} }, String, Array, JSON, Promise, Object, Number, Intl },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async () => ({}), watch: () => () => {} },
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {}, working: work => work() }) },
      './SettingsFields': { hasChanges: () => false, hasSecretChanges: () => false, inEffect: held => held, readRows: () => new Promise(() => {}), readSettings: () => new Promise(() => {}), readLists: async () => lists, listChanged: () => false, writeList: async () => {}, writeSecrets: async () => {}, writeSettings: async () => {}, waitsForRestart: () => false, onRestartWaits: () => () => {} },
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      './Switch': { default: () => null },
      './RestartNotice': { default: () => null },
      '../fontProbe': { availableFonts: names => names },
    },
  })
  return textOf(await mount(settings.default, {}).settle()).replace(/\s+/g, ' ')
}

async function main() {
  const empty = await shown({ 'platforms.allowed_chat_ids': [], 'platforms.allowed_user_ids': [] })
  const daemon = fs.readFileSync(path.resolve(__dirname, '../../crates/resolute/src/agents/connector.rs'), 'utf8')
  assert.match(daemon, /the daemon does not connect/, 'the daemon does not refuse an unlisted bot, so this test measures the wrong thing')
  assert.match(daemon, /group conversations are blocked/, 'the daemon does not block groups when no person is listed, so this test measures the wrong thing')
  assert.match(empty, /Allowed chats/, 'the Settings page does not show the list that decides which conversations reach the agent: ' + empty.slice(0, 300))
  assert.doesNotMatch(empty, /every conversation reaches it|lets everyone in|answers anyone/, 'the Settings page says an empty list answers everyone, and the daemon does not connect the bot')
  assert.match(empty, /does not connect the bot until you pair your own chat\. Press Connect your own chat on the bot card below, or add a chat or channel ID\./, 'the Settings page does not say what the daemon does with a bot that has no allowed chats, and that pairing your own chat connects it')
  assert.match(empty, /group chats are blocked/, 'the Settings page does not say what the daemon does with groups when no person is listed')
  assert.doesNotMatch(empty, /config\.toml/, 'the Settings page still sends the operator to config.toml for a list it can edit itself')
  const listed = await shown({ 'platforms.allowed_chat_ids': ['-100245'], 'platforms.allowed_user_ids': ['7781'] })
  assert.match(listed, /-100245/, 'the control failed: a listed chat is not shown')
  assert.doesNotMatch(listed, /does not connect the bot/, 'the control failed: the empty-list sentence shows beside a list that has a chat')
  console.log('PASS platform words: an empty allowed-chats list says the daemon does not connect the bot, an empty people list says groups are blocked, and neither sends the operator to config.toml (' + empty.length + ' characters read)')
}

main().catch(error => { console.error(error); process.exitCode = 1 })
