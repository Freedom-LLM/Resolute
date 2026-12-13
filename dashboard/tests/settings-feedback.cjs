const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount, button } = require('./render.cjs')
const component = name => path.join(harness.src, 'components', name)
const draft = { markDirty: () => {}, register: () => () => {}, working: run => run() }
function options(reply, extra = {}) {
  return {
    level: 'admin',
    globals: { window: { setTimeout, clearTimeout, setInterval: () => 1, clearInterval: () => {} } },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply, watch: () => () => {} },
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': harness.placeholders(component('SettingsDraft.tsx'), { useDraft: () => draft }),
      './RestartNotice': { default: () => null },
      ...extra,
    },
  }
}
function field(tree, label) {
  const held = nodes(tree).find(node => node.type === 'label' && textOf(node) === label)
  assert.ok(held, label)
  return nodes(tree).find(node => node.props.id === held.props.htmlFor)
}
async function tokens() {
  let save
  draft.register = run => { save = run; return () => {} }
  let refused = true
  const module = harness.load(component('SettingsConfigurations.tsx'), {
    ...options(async request => {
      if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, secret: true, held: false })) }
      if (request.type === 'agents') return { platforms: [], whole: true }
      assert.equal(request.type, 'secret.set')
      if (refused && request.key === 'platforms.discord.token') throw new Error('token refused')
      return {}
    }),
    expose: '\nexports.PlatformsSetting = PlatformsSetting;',
  })
  const page = mount(module.PlatformsSetting, {})
  let tree = await page.settle()
  field(tree, 'Telegram bot token').props.onChange({ target: { value: 'first-token' } })
  field(tree, 'Discord bot token').props.onChange({ target: { value: 'second-token' } })
  await page.settle()
  await assert.rejects(save(), /token refused/)
  tree = await page.settle()
  const saysStored = label => {
    const id = field(tree, label).props['aria-describedby']
    return id && textOf(nodes(tree).find(node => node.props.id === id)).includes('Stored')
  }
  assert.ok(saysStored('Telegram bot token'), 'a confirmed token save must say Stored even when another token fails')
  assert.ok(!saysStored('Discord bot token'), 'a refused token must not say Stored')
  refused = false
  await save()
  tree = await page.settle()
  assert.ok(saysStored('Discord bot token'), 'a newly saved token must say Stored without reopening')
  console.log('PASS platform token feedback on partial and complete saves')
}
async function provider() {
  const sent = []
  const module = harness.load(component('SettingsProviders.tsx'), {
    ...options(async request => {
      sent.push(request)
      if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, value: 'https://saved.example/v1' })) }
      assert.equal(request.type, 'provider.reach')
      return { models: 2, endpoint: request.base_url }
    }),
    expose: '\nexports.ProviderRow = ProviderRow;',
  })
  const props = { provider: { key: 'openrouter', label: 'Provider', baseUrl: 'https://saved.example/v1', needsKey: true, local: false, own: false }, chosen: true, onChosen: () => {} }
  for (let reopened = 0; reopened < 2; reopened++) {
    const page = mount(module.ProviderRow, props)
    const tree = await page.settle()
    button(tree, 'Check').props.onClick()
    assert.match(textOf(await page.settle()), /2 model\(s\) offered/)
  }
  const checks = sent.filter(request => request.type === 'provider.reach')
  assert.equal(checks.length, 2)
  assert.ok(checks.every(request => request.api_key === '' && request.base_url === 'https://saved.example/v1'), 'reopened Check leaves the held key in the daemon')
  console.log('PASS reopened provider Check keeps credentials in the daemon')
}
async function updates() {
  let tick, hear, cleared = false, stopped = false
  let status = { mode: 'prompted', current: 'present', available: null }
  const opts = options(async () => { if (status instanceof Error) throw status; return status })
  opts.globals.window = { setInterval: (run, ms) => { assert.equal(ms, 30000); tick = run; return 1 }, clearInterval: () => { cleared = true } }
  opts.imports['../daemon'].watch = run => { hear = run; return () => { stopped = true } }
  const module = harness.load(component('SettingsUpdates.tsx'), opts)
  const page = mount(module.default, {})
  assert.doesNotMatch(textOf(await page.settle()), /Available:/)
  status = { ...status, available: 'next' }
  hear({ type: 'update.available' })
  assert.match(textOf(await page.settle()), /Available: next/)
  status = { ...status, mode: 'off', available: null }
  hear({ type: 'settings.changed' })
  assert.match(textOf(await page.settle()), /Mode: Off/)
  status = new Error('status unavailable')
  tick()
  assert.match(textOf(await page.settle()), /status unavailable/)
  status = { mode: 'automatic', current: 'present', available: 'later' }
  tick()
  const tree = await page.settle()
  assert.match(textOf(tree), /Available: later/)
  assert.doesNotMatch(textOf(tree), /status unavailable/)
  mount(() => null, {})
  assert.ok(cleared && stopped, 'leaving the tab must cancel its timer and subscription')
  console.log('PASS update events, polling, failure recovery and cleanup while the tab stays open')
}
async function main() { await tokens(); await provider(); await updates() }
main().catch(error => { console.error(error); process.exitCode = 1 })
