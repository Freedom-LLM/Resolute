const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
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

async function framed(name, file, props, label, answer = () => ({}), extra = {}, stripes = 1) {
  const tree = await shown(file, props, answer, extra).settle()
  const heroes = classed(tree, 'pg-hero')
  assert.equal(heroes.length, 1, file + ' is drawn without the page header the project page carries (pg-hero): it is a bare list or form')
  assert.equal(heroes[0].props['aria-label'], label, file + ' draws a header labeled for another page')
  assert.equal(classed(tree, 'pg-stripe').length, stripes, stripes === 1 ? file + ' has no hairline under its header' : file + ' draws a hairline above its header card, a stray line the page does not want')
  assert.ok(classed(tree, 'pg-card').length >= 1, file + ' draws its content outside any card')
  console.log('PASS ' + name + ': ' + file + (stripes === 1 ? ' is drawn with the shared page header, hairline and card' : ' is drawn with the shared page header and card, and no stray line above the header'))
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
  pageplugins: () => framed('pageplugins', 'components/Plugins.tsx', {}, 'Plugins at a glance', () => ({}), {}, 0),
  pageskills: () => framed('pageskills', 'components/Skills.tsx', {}, 'Skills at a glance', request => (request.type === 'skills' ? { skills: [], not_loaded: [], directory: '/home/someone/.resolute/skills' } : {}), {}, 0),
  pagecanaries: () => framed('pagecanaries', 'components/Canaries.tsx', { watching: null, onWatch: async () => {} }, 'Canaries at a glance', request => (request.type === 'canaries' ? { canaries: [] } : {}), {}, 0),
  pageautomations: () => framed('pageautomations', 'components/Automations.tsx', {}, 'Automations at a glance', () => ({}), {}, 0),
  pageschedule: () => framed('pageschedule', 'components/Schedule.tsx', {}, 'Schedule at a glance', () => ({}), {}, 0),
  pagelibrary: () => framed('pagelibrary', 'components/Library.tsx', { onUse() {} }, 'Prompt library at a glance', () => ({}), {}, 0),
  pagenotes: () => framed('pagenotes', 'components/Notes.tsx', { onDirty() {}, onCloseOverlay() {} }, 'Notes at a glance', () => ({}), {}, 0),
  pagechroniclefull: () => framed('pagechroniclefull', 'components/ChroniclePage.tsx', { session: 's_one', seq: null, onClose() {} }, 'This session at a glance', request => (request.type === 'chronicle.steps' ? { steps: [], unreadable_lines: 0, chain: '' } : {}), {}, 0),
  pagesettings: () => framed('pagesettings', 'components/SettingsPanel.tsx', { onDirty() {}, onSave() {}, onCancel() {} }, 'Settings at a glance', () => ({}), SETTINGS_SECTIONS, 0),
  settingsquietstate: async () => {
    const tree = await shown('components/SettingsPanel.tsx', { onDirty() {}, onSave() {}, onCancel() {} }, () => ({}), SETTINGS_SECTIONS).settle()
    assert.equal(classed(tree, 'pg-stat').length, 0, 'Settings draws its saved state as a ring in the page header (pg-stat), the look the project page has no place for')
    const feet = classed(tree, 'settings__foot')
    assert.equal(feet.length, 1, 'Settings General draws no foot holding Save and Cancel')
    const inFoot = nodes(feet[0])
    assert.ok(inFoot.some(node => node.type === 'button' && textOf(node).trim() === 'Save'), 'the Settings foot holds no Save button')
    const state = inFoot.filter(node => typeof node.props.className === 'string' && node.props.className.split(' ').includes('settings__state'))
    assert.equal(state.length, 1, 'the saved state is not said beside Save and Cancel')
    assert.equal(textOf(state[0]).trim(), 'No changes', 'the saved state beside Save and Cancel says something else on an untouched page')
    const plugins = await shown('components/Plugins.tsx', {}, () => ({})).settle()
    assert.equal(classed(plugins, 'pg-stat').length, 1, 'the control failed: a page header that does carry a count ring is not seen to carry one, so the ring check above proves nothing')
    console.log('PASS settingsquietstate: Settings says its saved state as words beside Save and Cancel, with no ring in its header')
  },
  settingsnamedonce: async () => {
    const fs = require('node:fs')
    const panel = fs.readFileSync(path.join(harness.src, 'components/SettingsPanel.tsx'), 'utf8')
    const sections = [...panel.match(/items: \[([^\]]*)\]/)[1].matchAll(/'([^']+)'/g)].map(found => found[1])
    assert.ok(sections.length >= 7, 'the control failed: the Settings sections were not read from SettingsPanel.tsx: ' + JSON.stringify(sections))
    const repeated = name => new RegExp('<h[1-6][^>]*>' + name + '</h[1-6]>')
    assert.ok(repeated('Updates').test('<h3>Updates</h3>') && repeated('MCP').test('<h4 className="fields__heading">MCP</h4>'), 'the control failed: a heading that repeats a section name is not seen')
    const drawnBy = { General: ['SettingsGeneral', 'SettingsIdentity', 'SettingsLimits', 'SettingsTimeZone'], Devices: ['SmartHomeDevices', 'SettingsDevices', 'SettingsUserPassword'], Agents: ['SettingsAgents'], Backups: ['SettingsBackups'], MCP: ['SettingsMcp'], Providers: ['SettingsProviders', 'SettingsModels'], Configurations: ['SettingsConfigurations'], Updates: ['SettingsUpdates'] }
    assert.deepEqual(Object.keys(drawnBy).sort(), [...sections].sort(), 'the control failed: Settings has a section this check does not know which components draw')
    const found = []
    for (const name of sections) {
      for (const component of drawnBy[name]) {
        const source = fs.readFileSync(path.join(harness.src, 'components', component + '.tsx'), 'utf8')
        if (repeated(name).test(source)) found.push(component + ': ' + name)
      }
    }
    assert.deepEqual(found, [], 'a Settings section repeats its own name as a heading under the header card and the small-caps label that already say it: ' + found.join(', '))
    console.log('PASS settingsnamedonce: no Settings section repeats its name under its header card and label (' + sections.join(', ') + ')')
  },
  scheduleuncolored: async () => {
    const at = Math.floor(Date.now() / 1000)
    const chips = async color => {
      const occurrence = { event_id: 3, starts_at: at, ends_at: at + 3600, all_day: false, title: 'Sounding run', location: '', notes: '', color, repeat: 'never' }
      const tree = await shown('components/Schedule.tsx', {}, request => (request.action === 'between' ? { occurrences: [occurrence] } : {})).settle()
      return nodes(tree).filter(node => node.props?.className === 'ev')
    }
    const painted = await chips('#3b82f6')
    assert.equal(painted.length, 1, 'the control failed: an event in this month is not drawn as a chip, so the check below proves nothing')
    assert.equal(painted[0].props.style?.background, '#3b82f6', 'the control failed: a colored event is not drawn in its color')
    const bare = await chips('')
    assert.equal(bare.length, 1, 'an event with no color is not drawn on the calendar')
    const style = bare[0].props.style
    assert.ok(style === undefined || (typeof style.background === 'string' && style.background.length > 0), 'an event with no color is drawn with ink picked for a background it does not have, so its text is dark on the dark page: ' + JSON.stringify(style))
    console.log('PASS scheduleuncolored: an event with no color keeps the page default chip, and a colored one is drawn in its color')
  },
  ringsingular: async () => {
    const caption = async (file, props, answer) => {
      const tree = await shown(file, props, answer).settle()
      const ring = classed(tree, 'pg-stat')
      assert.equal(ring.length, 1, file + ' draws no count ring, so its caption cannot be read')
      return textOf(nodes(ring[0]).find(node => node.type === 'small')).trim()
    }
    const prompt = n => ({ id: n, name: 'Prompt ' + n, category: '', description: '', icon: '', body: 'b', color: '', favorite: false, uses: 0 })
    const note = n => ({ folder: '', title: 'Note ' + n, modified: 1, bytes: 1, path: '/n' + n + '.md' })
    const said = []
    for (const [file, props, row, key, one, many] of [
      ['components/Library.tsx', { onUse() {} }, prompt, 'prompts', 'prompt', 'prompts'],
      ['components/Notes.tsx', { onDirty() {}, onCloseOverlay() {} }, note, 'notes', 'note', 'notes'],
    ]) {
      const rows = count => request => (request.action === 'list' ? { [key]: Array.from({ length: count }, (_, i) => row(i + 1)) } : {})
      const two = await caption(file, props, rows(2))
      assert.equal(two, many, 'the control failed: ' + file + ' does not caption two as "' + many + '" (it says "' + two + '"), so the check of one proves nothing')
      const single = await caption(file, props, rows(1))
      if (single !== one) said.push(file + ' captions a count of one as "' + single + '"')
    }
    assert.deepEqual(said, [], 'A count ring says a plural noun under 1: ' + said.join('; '))
    console.log('PASS ringsingular: a count ring of one says "prompt" and "note", and of two "prompts" and "notes"')
  },
  floatsopaque: async () => {
    const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
    const rules = [...css.matchAll(/(^|\n)([^{}@/][^{}]*?)\{([^{}]*)\}/g)].map(found => ({ selectors: found[2].split(',').map(one => one.trim()), body: found[3] }))
    const declared = (selector, name) => rules.filter(rule => rule.selectors.includes(selector)).flatMap(rule => [...rule.body.matchAll(new RegExp('(?:^|;|\\n)\\s*' + name.replace(/[-]/g, '\\-') + ':\\s*([^;]+);', 'g'))].map(found => found[1].trim()))
    const darkScopes = ['.app', '.overlay']
    const tokenIn = (scope, name) => {
      const here = declared(scope, name)
      if (here.length > 0) return here[here.length - 1]
      const scoped = rules.filter(rule => rule.selectors.some(one => one.endsWith(' ' + scope) || one === scope)).flatMap(rule => [...rule.body.matchAll(new RegExp('(?:^|;|\\n)\\s*' + name + ':\\s*([^;]+);', 'g'))].map(found => found[1].trim())).pop()
      if (scoped !== undefined) return scoped
      return rules.filter(rule => rule.selectors.includes(":root[data-theme='dark']")).flatMap(rule => [...rule.body.matchAll(new RegExp('(?:^|;|\\n)\\s*' + name + ':\\s*([^;]+);', 'g'))].map(found => found[1].trim())).pop()
    }
    const opaque = (value, scope, seen = []) => {
      const said = value.trim()
      const variable = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.+))?\)$/.exec(said)
      if (variable) {
        if (seen.includes(variable[1])) return false
        const held = tokenIn(scope, variable[1])
        if (held !== undefined) return opaque(held, scope, [...seen, variable[1]])
        return variable[2] !== undefined && opaque(variable[2], scope, [...seen, variable[1]])
      }
      if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(said)) return true
      const fn = /^rgba?\((.*)\)$/i.exec(said)
      if (fn) {
        const parts = fn[1].includes('/') ? fn[1].split('/') : fn[1].split(',')
        const alpha = fn[1].includes('/') ? parts[1] : parts.length === 4 ? parts[3] : '1'
        return Number(alpha.trim()) >= 1
      }
      return false
    }
    assert.equal(opaque('var(--raised)', '.overlay'), false, 'the control failed: the translucent --raised the overlays map is read as opaque, so this check cannot see a see-through box')
    assert.equal(opaque('var(--raised)', '.app'), true, 'the control failed: the chat\'s solid --raised from the dark theme is not read, so a box the chat draws in it would look see-through')
    assert.equal(opaque('var(--nothing-set, var(--also-unset))', '.overlay'), false, 'the control failed: a background naming only tokens nobody sets is read as opaque')
    assert.equal(opaque('#0d1322', '.app'), true, 'the control failed: a solid color is read as see-through')
    const floating = ['.menu', '.confirm__box', '.reminder', '.newNetwork__row', '.cal__picker']
    const seeThrough = []
    for (const selector of floating) {
      const backgrounds = [...declared(selector, 'background'), ...declared(selector, 'background-color')]
      assert.ok(backgrounds.length > 0, selector + ' has no background rule at all, so the text under it shows through')
      for (const scope of darkScopes) if (!opaque(backgrounds[backgrounds.length - 1], scope)) seeThrough.push(selector + ' in ' + scope + ': ' + backgrounds[backgrounds.length - 1])
    }
    assert.deepEqual(seeThrough, [], 'A box that floats over the page lets the page show through its words: ' + seeThrough.join('; '))
    console.log('PASS floatsopaque: menus, the confirm box, reminders, toasts and the month picker are opaque on the dark page and in every overlay')
  },
  sharedmemoryswitch: async () => {
    const sent = []
    let held = false
    const answer = request => {
      sent.push(request)
      if (request.type === 'agents') return { agents: [{ name: 'scout', role: 'research', installed: true, shared_memory: held }, { name: 'atlas', role: 'builder', installed: false, shared_memory: false }] }
      if (request.type === 'agent.shared_memory') { held = request.reads === true; return { agent: request.agent, shared_memory: held } }
      return {}
    }
    const page = shown('components/SettingsAgents.tsx', {}, answer)
    let tree = await page.settle()
    const switches = () => nodes(tree).filter(node => node.props?.role === 'switch')
    assert.ok(textOf(tree).includes('atlas') === false, 'an agent that is not installed is offered a shared memory switch, which the daemon cannot set')
    assert.equal(switches().length, 1, 'the installed agent has no shared memory switch')
    assert.equal(switches()[0].props['aria-checked'], false, 'the switch says the agent reads the shared memory before the operator turned it on')
    switches()[0].props.onClick()
    tree = await page.settle()
    const asked = sent.filter(request => request.type === 'agent.shared_memory')
    assert.equal(JSON.stringify(asked), JSON.stringify([{ type: 'agent.shared_memory', agent: 'scout', reads: true }]), 'turning the switch on does not ask the daemon to let that agent read the shared memory')
    assert.equal(switches()[0].props['aria-checked'], true, 'the switch does not show what the daemon answered')
    assert.ok(textOf(tree).includes('scout now reads your shared memory.'), 'the change is not said')
    switches()[0].props.onClick()
    tree = await page.settle()
    assert.equal(JSON.stringify(sent.filter(request => request.type === 'agent.shared_memory').at(-1)), JSON.stringify({ type: 'agent.shared_memory', agent: 'scout', reads: false }), 'turning the switch off does not revoke it')
    assert.equal(switches()[0].props['aria-checked'], false, 'the switch stays on after the daemon revoked it')
    console.log('PASS sharedmemoryswitch: each installed agent has a shared memory switch that grants and revokes through agent.shared_memory and shows what the daemon answered')
  },
  darkpagesinlight: async () => {
    const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
    const bodyOf = head => {
      const at = css.indexOf(head)
      assert.ok(at >= 0, 'the control failed: no rule starts with ' + JSON.stringify(head))
      return css.slice(at, css.indexOf('}', at))
    }
    const tokens = body => new Set([...body.matchAll(/(--[\w-]+):/g)].map(found => found[1]))
    const light = tokens(bodyOf(":root[data-theme='light'] {"))
    const dark = tokens(bodyOf('.overlay,\n.chroniclePage {\n  --ground'))
    assert.ok(light.size > 20 && light.has('--danger') && light.has('--ink'), 'the control failed: the light theme\'s tokens were not read')
    assert.ok(dark.has('--ink') && dark.has('--ground'), 'the control failed: the dark pages\' own token rule was not read')
    const leaking = [...light].filter(name => !dark.has(name))
    assert.deepEqual(leaking, [], 'The pages that stay dark in both themes (every overlay and the Chronicle) take these colors from the light theme, so in light mode they draw light-theme ink on the dark page: ' + leaking.join(' '))
    console.log('PASS darkpagesinlight: every color the light theme sets is set again by the pages that stay dark, so nothing light-theme reaches their dark ground (' + light.size + ' tokens)')
  },
  commandsnotbackticks: async () => {
    const reason = 'The daemon is not answering here. Retrying. Start: `resolute daemon start`. Address: `resolute dashboard`.'
    const light = await shown('components/ConnectionStatus.tsx', { state: 'error', why: reason }, () => ({})).settle()
    assert.ok(!textOf(light).includes('`'), 'the connection light shows Markdown backticks around a command: ' + textOf(light))
    assert.ok(textOf(light).includes('resolute daemon start'), 'the control failed: the connection reason is not on the light at all: ' + textOf(light))
    assert.ok(nodes(light).some(node => node.type === 'code' && String(node.props.children) === 'resolute daemon start'), 'the command on the connection light is not drawn as code')
    assert.ok(!String(light.props.title ?? '').includes('`') && String(light.props.title ?? '').includes('resolute daemon start'), 'the connection light hover shows backticks or drops the reason: ' + light.props.title)
    const chips = nodes(light).filter(node => node.type === 'code')
    assert.ok(chips.length === 2 && chips.every(node => String(node.props.className).split(' ').includes('md__chip')), 'a command chip on the connection light is not marked to stay on one line: ' + chips.map(node => node.props.className).join(', '))
    const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
    const chipRule = css.slice(css.indexOf('\n.md__chip {'), css.indexOf('}', css.indexOf('\n.md__chip {')))
    assert.ok(css.includes('\n.md__chip {') && /white-space: nowrap;/.test(chipRule), 'a command chip may break inside the command, so `resolute daemon` and `start` land on two lines: ' + chipRule)
    assert.ok(/padding: 1px 2px;/.test(chipRule), 'a command chip keeps the wide padding of a code block, which reads as a space before the period that follows it: ' + chipRule)
    const glued = nodes(light).filter(node => node.type === 'span' && node.props && node.props.className === 'md__chipWith')
    assert.ok(glued.length === 2 && glued.every(node => /^[.]$/.test(textOf(node).slice(-1))), 'the period after a command chip can wrap onto the next line by itself: ' + glued.map(textOf).join(' | '))
    assert.ok(textOf(light).includes('resolute daemon start. Address: resolute dashboard.'), 'gluing the period to the chip lost or doubled it: ' + textOf(light))
    const glueRule = css.slice(css.indexOf('\n.md__chipWith {'), css.indexOf('}', css.indexOf('\n.md__chipWith {')))
    assert.ok(css.includes('\n.md__chipWith {') && /white-space: nowrap;/.test(glueRule), 'a chip and the period after it may still break apart: ' + glueRule)
    const longCommand = 'sudo RESOLUTE_HOME=/home/tester/.local/share/resolute /usr/local/bin/resolute setup credentials'
    const longLight = await shown('components/ConnectionStatus.tsx', { state: 'error', why: 'Reset it with `' + longCommand + '`.' }, () => ({})).settle()
    const longChip = nodes(longLight).find(node => node.type === 'code')
    assert.ok(longChip && String(longChip.props.children) === longCommand, 'the control failed: the long command is not drawn as code: ' + textOf(longLight))
    assert.ok(String(longChip.props.className).split(' ').includes('md__chip--long') && !nodes(longLight).some(node => node.props && node.props.className === 'md__chipWith'), 'a long command chip is held on one line, so it runs out of a narrow box: ' + longChip.props.className)
    const longRule = css.slice(css.indexOf('\n.md__chip--long {'), css.indexOf('}', css.indexOf('\n.md__chip--long {')))
    assert.ok(/white-space: normal;/.test(longRule) && /overflow-wrap: anywhere;/.test(longRule), 'a long command chip cannot wrap: ' + longRule)
    const none = await shown('components/SettingsAgents.tsx', {}, request => (request.type === 'agents' ? { agents: [], multi_agent: true } : {})).settle()
    assert.ok(textOf(none).includes('resolute agent install <path>'), 'the control failed: the empty Agents page does not say how to add one: ' + textOf(none))
    assert.ok(!textOf(none).includes('`'), 'the empty Agents page shows Markdown backticks around a command: ' + textOf(none))
    const level = harness.load(path.join(harness.src, 'components/pageLevel.ts'), { imports: { react } })
    for (const held of [null, 'read']) {
      const said = level.pageNeeds(held, 'admin')
      assert.ok(typeof said === 'string' && said.includes('on the machine'), 'the control failed: the Admin reason does not say how to act on the machine: ' + said)
      assert.ok(!said.includes('`'), 'a reason shown as hover text and on the question card carries Markdown backticks: ' + said)
    }
    console.log('PASS commandsnotbackticks: the connection light, the empty Agents page and the Admin reason show commands without raw Markdown backticks')
  },
  pagecontrol: async () => {
    const tree = await shown('components/SessionGrants.tsx', { session: 's_one' }, () => ({})).settle()
    assert.equal(classed(tree, 'pg-hero').length, 0, 'the control failed: a component that draws no page header is seen to draw one, so the cases above prove nothing')
    console.log('PASS pagecontrol: a component without the shared header is seen to have none')
  },
}

Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
