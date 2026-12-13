const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')
const harness = require('./harness.cjs')

function load(file, imports, expose = '') {
  return harness.load(path.join(__dirname, '../src/components', file), {
    level: 'admin',
    globals: { window: { dispatchEvent() {}, addEventListener() {}, removeEventListener() {} } },
    imports: { './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }), ...imports },
    expose,
  })
}

const calls = []
const stored = {}
const daemon = { reply: async request => { if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, value: stored[key] ?? '' })) }; calls.push(request); return {} } }
const fields = load('SettingsFields.ts', { '../daemon': daemon })

async function deltas() {
  stored.endpoint = 'old'
  const held = { endpoint: 'old' }
  assert.equal(fields.hasChanges({ endpoint: 'old', absent: '' }, held), false)
  await fields.writeSettings({ endpoint: 'new', absent: '' }, held)
  assert.equal(calls.length, 1, 'Only a changed value is written, not an absent empty field')
  assert.equal(calls[0].key, 'endpoint')
  assert.equal(fields.hasChanges({ endpoint: 'new' }, held), false)
  await fields.writeSettings({ endpoint: 'new' }, held)
  assert.equal(calls.length, 1, 'A completed save must update its baseline')
  const secrets = {}
  assert.equal(fields.hasSecretChanges({ token: 'value' }, secrets), true)
  await fields.writeSecrets({ token: 'value', empty: '' }, secrets)
  await fields.writeSecrets({ token: 'value' }, secrets)
  assert.equal(calls.length, 2, 'An unchanged credential must not be resent')
  assert.equal(fields.hasSecretChanges({ token: 'value' }, secrets), false)
  console.log('PASS deltas: changed fields only, absent empties preserved, successful baselines retained')
}

async function underneath() {
  calls.length = 0
  const held = { 'operator.name': 'as read', 'operator.agent_name': 'kept' }
  stored['operator.name'] = 'written elsewhere'
  stored['operator.agent_name'] = 'kept'
  await assert.rejects(
    fields.writeSettings({ 'operator.name': 'typed here', 'operator.agent_name': 'typed too' }, held),
    error => /operator\.name: changed elsewhere to "written elsewhere"/.test(error.message) && /Saved: operator\.agent_name/.test(error.message),
  )
  assert.deepEqual(calls.map(call => call.key), ['operator.agent_name'], 'A setting changed elsewhere since it was read is not written over, and the others still are')
  await fields.writeSettings({ 'operator.name': 'typed here', 'operator.agent_name': 'typed too' }, held)
  assert.deepEqual(calls.map(call => call.key), ['operator.agent_name', 'operator.name'], 'A second save, after the page said so, writes over it')
  stored['operator.name'] = 'typed here'
  calls.length = 0
  const cleared = { 'operator.name': 'as read' }
  stored['operator.name'] = ''
  await assert.rejects(
    fields.writeSettings({ 'operator.name': 'typed here' }, cleared),
    error => /operator\.name: cleared elsewhere/.test(error.message),
    'A setting cleared elsewhere since it was read was written over without a word',
  )
  assert.deepEqual(calls.map(call => call.key), [], 'A setting cleared elsewhere since it was read was written over')
  await fields.writeSettings({ 'operator.name': 'typed here' }, cleared)
  assert.deepEqual(calls.map(call => call.key), ['operator.name'], 'A second save, after the page said so, writes over the clearing')
  stored['operator.name'] = 'typed here'
  console.log('PASS underneath: a setting changed or cleared elsewhere is named and not written over until saved again')
}

function nodes(tree) {
  if (!tree || typeof tree === 'boolean') return []
  if (Array.isArray(tree)) return tree.flatMap(nodes)
  if (typeof tree.type === 'function' && tree.type.name.startsWith('PageAction')) return nodes(tree.type(tree.props))
  return [tree, ...nodes(tree.props?.children)]
}

function hooks(states, suppliedRef) {
  let index = 0
  const effects = []
  return {
    effects,
    react: {
      useState: initial => { const at = index++; if (!(at in states)) states[at] = initial; return [states[at], value => { states[at] = typeof value === 'function' ? value(states[at]) : value }] },
      useRef: initial => ({ current: suppliedRef ?? initial }),
      useId: () => 'field',
      useCallback: value => value,
      useMemo: value => value(),
      useEffect: effect => effects.push(effect),
    },
  }
}
const jsx = { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }) }

async function provider() {
  const h = hooks(['http://127.0.0.1:12345/v1', '', 'idle', false, '', true])
  let save
  let pending
  let chosen = 0
  const module = load('SettingsProviders.tsx', {
    react: h.react, 'react/jsx-runtime': jsx,
    '../reachable': { useTimesReached: () => 0 },
    './CouldNotRead': { CouldNotRead: 'read-error' },
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (s, p) => { save = s; pending = p } }) },
    '../daemon': daemon, '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': fields,
  }, '\nexports.row = ProviderRow;')
  module.row({ provider: { key: 'custom', label: 'Custom', baseUrl: '', needsKey: true, local: false }, chosen: false, onChosen: () => chosen++ })
  h.effects.at(-1)()
  assert.equal(pending(), true)
  await save()
  assert.equal(chosen, 0, 'Saving fields must not select a provider')
  assert.equal(calls.length, 1)
  assert.equal(calls[0].type, 'setting.set')
  assert.equal(calls[0].key, 'providers.custom.base_url')
  assert.equal(pending(), false, 'The provider stops being pending after its fields are stored')
  await save()
  assert.equal(calls.length, 1, 'A later save cannot repeat an earlier provider draft')
  console.log('PASS provider: one endpoint write, no backend selection, no repeat save')
  const unread = hooks(['', '', 'idle', false, '', false, 'Connection lost'])
  let registered = false
  const unloaded = load('SettingsProviders.tsx', {
    react: unread.react, 'react/jsx-runtime': jsx,
    '../reachable': { useTimesReached: () => 0 },
    './CouldNotRead': { CouldNotRead: 'read-error' },
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() { registered = true } }) },
    '../daemon': daemon, '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': fields,
  }, '\nexports.row = ProviderRow;')
  const tree = nodes(unloaded.row({ provider: { key: 'custom', label: 'Custom', baseUrl: '', needsKey: true, local: false }, chosen: false, onChosen() {} }))
  unread.effects.at(-1)()
  assert.equal(registered, false, 'Unread settings must not register a saver')
  assert.equal(tree.find(node => node.type === 'read-error').props.why, 'Connection lost')
  assert.equal(tree.filter(node => node.type === 'button').every(node => node.props.disabled), true, 'Unread provider settings must not be checked or selected')
  assert.equal(tree.filter(node => node.type === 'input').every(node => node.props.readOnly), true)
  console.log('PASS unread provider: visible reason, no saver, no enabled action')
}

async function ownSave() {
  const sent = []
  const typed = 'https://api.groq.example/openai/v2'
  const row = (states, onRegister) => {
    const h = hooks(states)
    let chosen = 0
    const own = { reply: async request => { if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, value: '' })) }; sent.push(request); return request.type === 'provider.save' ? { chosen: request.provider, endpoint: request.base_url, key_stored: false, secrets_file: '' } : {} } }
    const module = load('SettingsProviders.tsx', {
      react: h.react, 'react/jsx-runtime': jsx,
      '../reachable': { useTimesReached: () => 0 },
      './CouldNotRead': { CouldNotRead: 'read-error' },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: onRegister, working: async work => work() }) },
      '../daemon': own, '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': load('SettingsFields.ts', { '../daemon': own }),
    }, '\nexports.row = ProviderRow;')
    module.row({ provider: { key: 'groq', label: 'Groq', baseUrl: '', needsKey: true, local: false, own: true }, chosen: false, onChosen() { chosen++ } })
    h.effects.at(-1)()
    return () => chosen
  }
  let save
  let pending
  const chosen = row([typed, '', 'idle', false, '', true], (s, p) => { save = s; pending = p })
  assert.ok(save !== undefined, 'An endpoint typed for a provider the operator added registers nothing for Save to store')
  assert.equal(pending(), true, 'An endpoint typed for a provider the operator added is not pending for Save')
  await save()
  assert.ok(!sent.some(request => request.type === 'provider.save'), 'Save on an added provider selects it as the active provider: ' + JSON.stringify(sent))
  assert.equal(JSON.stringify(sent), JSON.stringify([{ type: 'setting.set', key: 'providers.groq.base_url', value: typed }]), 'Save does not store the added provider\'s endpoint under that provider alone, as a built-in one\'s is stored: ' + JSON.stringify(sent))
  assert.equal(chosen(), 0, 'Save on an added provider marks it chosen')
  assert.equal(pending(), false, 'The added provider stays pending after Save stored its endpoint')

  let untouchedPending
  row(['', '', 'idle', false, '', true], (s, p) => { untouchedPending = p })
  assert.ok(untouchedPending !== undefined, 'the control failed: an unedited added provider registers no save')
  assert.equal(untouchedPending(), false, 'the control failed: an unedited added provider is pending')
  assert.equal(sent.length, 1, 'the control failed: an unedited added provider sent something')
  console.log('PASS ownSave: an endpoint typed for a provider the operator added is pending, Save stores it as providers.<key>.base_url without selecting the provider, and an unedited one sends nothing')
}

async function footer() {
  for (const changed of [false, true]) {
    let ran = 0
    const savers = new Map([[async () => { ran++ }, { pending: () => changed, needed: () => 'admin' }], [async () => { throw new Error('Untouched saver ran') }, { pending: () => false, needed: () => 'admin' }]])
    const h = hooks(['General', null, false, 0], savers)
    const empty = { default: () => null }
    const module = load('SettingsPanel.tsx', {
      react: h.react, 'react/jsx-runtime': jsx,
      './SettingsGeneral': empty, './SettingsLimits': empty, './SettingsIdentity': empty, './SmartHomeDevices': empty, './SettingsUserPassword': empty,
      './SettingsProviders': empty, './SettingsConfigurations': empty,
      './SettingsDraft': { SettingsDraft: { Provider: 'provider' } },
      '../submitOnce': { useSubmitOnce: () => work => work },
    })
    let parentPending
    const tree = nodes(module.default({ onDirty() { parentPending = true }, onSave() { parentPending = false }, onCancel() {} }))
    h.effects[0]()
    assert.equal(parentPending, changed, 'The close confirmation must use the same pending state as the footer')
    const state = tree.find(node => node.props?.className === 'settings__state')
    assert.equal(state.props.children, changed ? 'Unsaved changes' : 'No changes', 'The footer must measure the writes actually pending')
    const save = tree.find(node => node.props?.children === 'Save')
    assert.equal(save.props.disabled, !changed)
    save.props.onClick()
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(ran, changed ? 1 : 0, 'Only a pending saver may run')
  }
  console.log('PASS footer: pending writes determine status, enablement, and dispatch')
}

async function selection() {
  const states = ['http://127.0.0.1:12345/v1', '', 'idle', false, '', true]
  const h = hooks(states)
  let pending
  let chosen = 0
  let release
  let working = false
  const module = load('SettingsProviders.tsx', {
    react: h.react, 'react/jsx-runtime': jsx,
    '../reachable': { useTimesReached: () => 0 },
    './CouldNotRead': { CouldNotRead: 'read-error' },
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (s, p) => { pending = p }, working: async work => { working = true; try { await work() } finally { working = false } } }) },
    '../daemon': { reply: request => { calls.push(request); return new Promise(resolve => { release = resolve }) } },
    '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': fields,
  }, '\nexports.row = ProviderRow;')
  const tree = nodes(module.row({ provider: { key: 'custom', label: 'Custom', baseUrl: '', needsKey: true, local: false }, chosen: false, onChosen: () => chosen++ }))
  h.effects.at(-1)()
  tree.find(node => node.props?.children === 'Save connection').props.onClick()
  assert.equal(working, true, 'Provider selection must enter the shared saving state')
  assert.equal(calls[0].type, 'provider.save', 'Saving the connection does not reach the daemon')
  assert.equal(chosen, 0, 'No success before the daemon answers')
  release({ chosen: 'custom', endpoint: states[0], key_stored: false })
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(chosen, 0, 'Saving a connection marked the provider in use, though the default model did not change')
  assert.equal(working, false)
  assert.equal(pending(), false, 'The endpoint sent in the selection is no longer pending')
  assert.match(states[4], /Custom connection saved/)
  console.log('PASS selection: shared in-flight state, the saved connection named after the reply and never called in use, exact saved baseline')
}

async function inFlight() {
  const states = ['General', null, false, 0, false, 0]
  const savers = new Map()
  const empty = { default: () => null }
  const render = () => {
    const h = hooks(states, savers)
    const module = load('SettingsPanel.tsx', {
      react: h.react, 'react/jsx-runtime': jsx,
      './SettingsGeneral': empty, './SettingsLimits': empty, './SettingsIdentity': empty, './SmartHomeDevices': empty, './SettingsUserPassword': empty, './SettingsProviders': empty, './SettingsConfigurations': empty,
      './SettingsDraft': { SettingsDraft: { Provider: 'provider' } }, '../submitOnce': { useSubmitOnce: () => work => work },
    })
    return nodes(module.default({ onDirty() {}, onSave() {}, onCancel() {} }))
  }
  let release
  const tree = render()
  const task = tree.find(node => node.type === 'provider').props.value.working(() => new Promise(resolve => { release = resolve }))
  assert.equal(render().find(node => node.props?.className === 'settings__state').props.children, 'Saving changes…')
  release()
  await task
  assert.equal(render().find(node => node.props?.className === 'settings__state').props.children, 'Changes saved')
  console.log('PASS in-flight: an active request cannot be described as no changes')
}

async function backend() {
  const connection = load('ConnectionStatus.tsx', { 'react/jsx-runtime': jsx })
  const tree = nodes(connection.default({ state: 'connected', why: null }))
  assert.ok(tree.some(node => Array.isArray(node.props?.children) && node.props.children.includes('Connected')), 'the control failed: the connection light does not say the daemon is connected')
  const canvas = fs.readFileSync(path.join(harness.src, 'components/Canvas.tsx'), 'utf8')
  assert.match(canvas, /<ModelSelect /, 'the control failed: the composer is not drawn from Canvas.tsx')
  assert.ok(!/BackendStatus|Check backend|backend\.status/.test(canvas), 'the chat window carries the backend check')
  assert.ok(!fs.existsSync(path.join(harness.src, 'components/BackendStatus.tsx')), 'the backend check component exists in the source tree')
  console.log('PASS backend: the chat window carries no backend check')
}

async function calendar() {
  const module = load('Schedule.tsx', { react: {}, 'react/jsx-runtime': jsx, './DayPanel': { default: 'day-panel' }, '../daemon': { store: async () => ({}) } })
  const value = { date: [2040, '02', '20'].join('-'), time: '10:00', endTime: '11:00', allDay: false, remind: '30' }
  assert.equal(module.calendarDraftProblem(value), null)
  for (const change of [{ time: '' }, { endTime: '09:00' }, { time: '25:00' }, { date: [2040, '02', '31'].join('-') }, { remind: 'later' }]) {
    assert.ok(module.calendarDraftProblem({ ...value, ...change }), JSON.stringify(change))
  }
  const states = [new Date(2040, 1, 1), { year: 2040, month: 1 }, [], value.date, null]
  const h = hooks(states)
  let writes = 0
  const zoneRead = { useOperatorZone: () => ({ zone: 'UTC', inEffect: 'UTC', read: true, failed: false }), ZONE_UNREAD_SAID: 'unread' }
  const wired = load('Schedule.tsx', { react: h.react, 'react/jsx-runtime': jsx, './DayPanel': { default: 'day-panel' }, '../daemon': { store: async () => { writes++; return {} } }, '../operatorZone': zoneRead })
  const panel = nodes(wired.default()).find(node => node.type === 'day-panel')
  assert.equal(await panel.props.onSave({ ...value, id: 0, endTime: '09:00' }), false)
  assert.equal(writes, 0, 'An invalid calendar draft must never reach storage')
  assert.match(states[4], /End time/)
  assert.equal(await panel.props.onSave({ ...value, id: 0 }), true)
  assert.equal(writes, 2, 'A valid calendar draft reaches storage and refreshes the listing')
  const sent = []
  const kept = load('Schedule.tsx', { react: hooks([new Date(2040, 1, 1), { year: 2040, month: 1 }, [], value.date, null]).react, 'react/jsx-runtime': jsx, './DayPanel': { default: 'day-panel' }, '../daemon': { store: async (which, action, args) => { sent.push({ action, args }); return {} } }, '../operatorZone': zoneRead })
  const editing = nodes(kept.default()).find(node => node.type === 'day-panel')
  const read = { ...value, id: 7, occurrenceAt: Date.UTC(2040, 1, 20, 10, 0) / 1000, remind: '0', remindAsRead: '0', version: 'v1' }
  assert.equal(await editing.props.onSave({ ...read, title: 'Retitled' }), true)
  const untouched = sent.find(one => one.action === 'update')
  assert.ok(untouched && !('reminder_secs' in untouched.args), 'a title edit sent back a lead the Calendar rounded to whole minutes, so a lead under half a minute is refused and any other is changed: ' + JSON.stringify(untouched))
  sent.length = 0
  assert.equal(await editing.props.onSave({ ...read, title: 'Retitled', remind: '15' }), true)
  const changed = sent.find(one => one.action === 'update')
  assert.equal(changed && changed.args.reminder_secs, 900, 'the control failed: a Remind field the operator changed was not sent: ' + JSON.stringify(changed))
  console.log('PASS calendar: malformed dates, clocks, reversed duration and reminder text are refused before serialization')
}

async function calendarPicker() {
  const render = states => {
    const h = hooks(states)
    const module = load('Schedule.tsx', { react: h.react, 'react/jsx-runtime': jsx, './DayPanel': { default: 'day-panel' }, '../daemon': { store: async () => ({}) } })
    return nodes(module.default())
  }
  const states = [new Date(2040, 1, 1), { year: 2040, month: 1 }, [], null, null]
  const heading = render(states).find(node => node.type === 'button' && String(node.props['aria-label'] ?? '').endsWith('choose a month and year'))
  assert.ok(heading, 'the month heading does not open anything')
  heading.props.onClick()
  const opened = states.findIndex(value => value === true)
  assert.ok(opened >= 0, 'clicking the month heading opened no picker')
  states[opened + 1] = '2041'
  const march = render(states).find(node => node.type === 'button' && node.props.children === new Date(2000, 2, 1).toLocaleDateString(undefined, { month: 'short' }))
  assert.ok(march, 'the open picker offers no month to choose')
  march.props.onClick()
  assert.equal(JSON.stringify(states[1]), JSON.stringify({ year: 2041, month: 2 }), 'choosing a month and year in the picker did not move the calendar there: ' + JSON.stringify(states))
  assert.equal(states[opened], false, 'the picker stayed open after a month was chosen')
  console.log('PASS calendarPicker: the month heading opens a month-and-year picker that moves the calendar')
}

async function automationSchedule() {
  const schedule = { frequency: 'daily', time: '09:00', weekday: 1, day: 1 }
  const pending = []
  const editor = (states, automation) => {
    const h = hooks(states)
    const module = load('AutomationEditor.tsx', {
      react: h.react, 'react/jsx-runtime': jsx, '../reachable': { useTimesReached: () => 0 },
      './PromptIcons': { ICON_GROUPS: [], PROMPT_ICONS: [], PromptGlyph: 'glyph' },
      './PromptColors': { PROMPT_COLORS: [], normalizeHex: value => value === '#fff' ? value : null, tileStyle: () => ({}) },
      './Switch': { default: 'switch' }, './ConfirmAction': { default: 'confirm' },
      './schedule': { ...load('schedule.ts', {}), DEFAULT_SCHEDULE: schedule },
      '../daemon': { reply: async () => ({}), store: () => new Promise(resolve => pending.push(resolve)) },
      '../submitOnce': { useSubmitOnce: () => work => work },
    })
    return { tree: nodes(module.default({ automation, onSave() {}, onCancel() {} })), effects: h.effects }
  }
  const save = tree => tree.find(node => node.props?.children === 'Save changes')
  const cronShown = tree => tree.find(node => node.props?.className === 'sched__cron')?.props.children

  const foreign = { id: 1, name: 'Task', instructions: 'Do work', cron: '*/15 * * * *', nextFires: [] }
  let states = []
  let { tree, effects } = editor(states, foreign)
  assert.equal(save(tree).props.disabled, false, 'An automation whose cron these controls cannot express opens ready to save it as it is')
  assert.equal(cronShown(tree), '*/15 * * * *', 'The cron the automation has is the one on screen')
  effects.at(-1)()
  assert.equal(pending.length, 0, 'Opening the editor composes nothing, so nothing can replace the cron the automation has')
  const time = tree.find(node => node.type === 'input' && node.props.type === 'time')
  time.props.onChange({ target: { value: '12:00' } })
  ;({ tree, effects } = editor(states, foreign))
  assert.equal(save(tree).props.disabled, true, 'Changing a control invalidates the cron on screen until the daemon has composed the new one')
  effects.at(-1)()
  assert.equal(pending.length, 1, 'A changed control asks the daemon to compose')
  pending.shift()({ cron: '0 12 * * *', reading: 'daily at noon', next_fires: [] })
  await new Promise(resolve => setImmediate(resolve))
  ;({ tree } = editor(states, foreign))
  assert.equal(save(tree).props.disabled, false, 'The exact composed schedule can be saved')
  assert.equal(cronShown(tree), '0 12 * * *', 'What is saved is what the daemon composed for the controls as typed')

  const known = { id: 2, name: 'Task', instructions: 'Do work', cron: '30 7 * * 1-5', nextFires: [] }
  ;({ tree, effects } = editor([], known))
  const timeShown = tree.find(node => node.type === 'input' && node.props.type === 'time')
  assert.equal(timeShown.props.value, '07:30', 'A cron these controls wrote is read back into them')
  assert.equal(save(tree).props.disabled, false)
  effects.at(-1)()
  assert.equal(pending.length, 0, 'Reading a cron back composes nothing')
  console.log('PASS automation: the cron on screen is the one saved, and only a changed control replaces it')
}

async function yourOwn() {
  const asked = []
  let added = null
  const imports = h => ({
    react: h.react, 'react/jsx-runtime': jsx,
    '../reachable': { useTimesReached: () => 0 },
    './CouldNotRead': { CouldNotRead: 'read-error' },
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() {}, working: work => work() }) },
    '../daemon': { reply: async request => { asked.push(request); return { chosen: 'groq' } } },
    '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': fields,
  })
  const closedStates = []
  const closed = load('SettingsProviders.tsx', imports(hooks(closedStates)), '\nexports.own = YourOwnProvider;')
  const link = nodes(closed.own({ onAdded() {} })).find(node => node.type === 'button')
  assert.equal(link.props.children, 'Configure your own provider')
  link.props.onClick()
  assert.equal(closedStates[0], true, 'The link does not open the form')

  const unnamed = load('SettingsProviders.tsx', imports(hooks([true, '', 'https://api.groq.com/openai/v1', '', false, ''])), '\nexports.own = YourOwnProvider;')
  const refused = nodes(unnamed.own({ onAdded() {} })).find(node => node.type === 'button' && node.props.children === 'Save connection')
  assert.equal(refused.props.disabled, true, 'A provider with no name can be added')

  const named = load('SettingsProviders.tsx', imports(hooks([true, 'Groq', 'https://api.groq.com/openai/v1', '', false, ''])), '\nexports.own = YourOwnProvider;')
  const add = nodes(named.own({ onAdded: () => { added = 'reloaded' } })).find(node => node.type === 'button' && node.props.children === 'Save connection')
  assert.equal(add.props.disabled, false)
  add.props.onClick()
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(JSON.stringify(asked), JSON.stringify([{ type: 'provider.save', provider: 'Groq', base_url: 'https://api.groq.com/openai/v1', api_key: '', create: true }]))
  assert.equal(added, 'reloaded', 'The page did not read the providers again after the daemon added one')
  console.log('PASS your own: the link opens the form, a nameless one is refused, one named is saved and the list read again')
}

async function stubs() {
  let said = null
  try {
    load('AutomationEditor.tsx', { react: {}, 'react/jsx-runtime': { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }) }, '../reachable': { useTimesReached: () => 0 }, './schedule': { DEFAULT_SCHEDULE: {}, FREQUENCIES: [], WEEKDAYS: [], formatWhen: () => '', untilText: () => '' }, '../daemon': { reply() {}, store() {} }, '../submitOnce': { useSubmitOnce: () => work => work } })
  } catch (error) {
    said = error.message
  }
  assert.ok(said !== null, 'A stub missing an export the editor uses must be refused at load')
  assert.match(said, /AutomationEditor\.tsx uses .*scheduleFromCron.* from \.\/schedule/, 'The refusal names the file, the export and the module: ' + said)
  console.log('PASS stubs: a stale stub is refused by name at load')
}

function restartTextFor(answer) {
  const restart = answer && answer.restart
  if (!restart) return 'Saved. Takes effect when the daemon restarts.'
  if (restart.state === 'scheduled') return 'Saved. The daemon restarts in a few seconds.'
  const names = (restart.waiting_for || []).map(one => one.agent || one.session)
  assert.equal(restart.state, 'waiting', 'a save reply carries a restart state the contract does not name: ' + JSON.stringify(restart))
  if (names.length === 1) return 'Saved. The daemon restarts when ' + names[0] + ' finishes its turn.'
  assert.fail('this case saves on a daemon with no turn in progress, and the reply waits for ' + JSON.stringify(restart))
}

async function restartNotice() {
  const given = process.env.RESOLUTE_SAVE_REPLIES
  assert.ok(given, 'This case reads the setting.set replies a real daemon gave, and was run without them')
  const replies = JSON.parse(given)
  const waits = Object.keys(replies).find(key => replies[key].daemon_restart === true)
  const atOnce = Object.keys(replies).find(key => replies[key].daemon_restart === false)
  assert.ok(waits && atOnce, 'The daemon gave no save that waits and none that applies at once: ' + given)
  const live = { reply: async request => request.type === 'settings' ? { settings: request.keys.map(key => ({ key, value: 'before' })) } : replies[request.key] }
  const written = load('SettingsFields.ts', { '../daemon': live })
  let told = 0
  written.onRestartWaits(() => { told++ })
  await written.writeSettings({ [waits]: 'after', [atOnce]: 'after' }, { [waits]: 'before', [atOnce]: 'before' })
  assert.equal(written.waitsForRestart(waits), true, 'A save the daemon said waits for a restart was not passed on to the page')
  assert.equal(written.waitsForRestart(atOnce), false, 'A save the daemon said applies at once was held as waiting for a restart')
  assert.equal(told, 1, 'The page was told of a change in what waits for a restart a number of times other than once')
  const notice = load('RestartNotice.tsx', { react: { useSyncExternalStore: (subscribe, snapshot) => snapshot() }, 'react/jsx-runtime': jsx, './SettingsFields': written })
  const beside = notice.default({ setting: waits })
  assert.ok(beside, waits + ' was saved, the daemon said it waits for a restart, and the page showed nothing beside it')
  assert.equal(beside.props.children, restartTextFor(replies[waits]), 'the notice does not say what the daemon said it will do with the restart: ' + JSON.stringify(replies[waits]))
  assert.equal(beside.props.role, 'status')
  assert.equal(notice.default({ setting: atOnce }), null, atOnce + ' applies at once and the page still showed a restart notice')

  const placed = []
  const notices = { default: function RestartNotice() {} }
  const general = load('SettingsGeneral.tsx', {
    react: hooks(['', '', true, '', '', 'discord', '', true, '']).react, 'react/jsx-runtime': jsx,
    './CouldNotRead': { CouldNotRead: 'read-error' }, './Reading': { Reading: 'reading' }, '../reachable': { useTimesReached: () => 0 },
    './Switch': { default: 'switch' }, './RestartNotice': notices,
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() {} }) }, './SettingsFields': fields,
  })
  const limits = load('SettingsLimits.tsx', {
    react: hooks([{}, true, '10', true, '']).react, 'react/jsx-runtime': jsx,
    './CouldNotRead': { CouldNotRead: 'read-error' }, './Reading': { Reading: 'reading' }, '../reachable': { useTimesReached: () => 0 },
    './Switch': { default: 'switch' }, './RestartNotice': notices,
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() {} }) }, './SettingsFields': fields,
  })
  for (const [panel, tree, keys] of [
    ['General', nodes(general.default()), ['operator.name', 'operator.agent_name', 'display.follow_the_latest', 'display.color', 'stores.notes', 'stores.automation_results', 'schedule.reminder_delivery', 'schedule.reminder_destination']],
    ['Limits', nodes(limits.default()), [limits.TOOL_OUTPUT_TRIM, limits.GREP_FILE_BYTES, limits.HOOK_INJECT_CHARS, limits.QUESTION_TIMEOUT]],
  ]) {
    const beside = tree.filter(node => node.type === notices.default).map(node => node.props.setting)
    assert.deepEqual([...beside].sort(), [...keys].sort(), panel + ': every field the panel saves needs its own restart notice beside it, once')
    placed.push(panel + ' ' + beside.length)
  }
  console.log('PASS restartNotice: ' + waits + ' says it waits for a restart, ' + atOnce + ' shows nothing extra; notices placed: ' + placed.join(', '))
}

async function colors() {
  const css = fs.readFileSync(path.join(__dirname, '../src/styles.css'), 'utf8')
  const rule = selector => { const at = css.indexOf('\n' + selector + ' {'); return at < 0 ? null : css.slice(at, css.indexOf('\n}', at)) }
  const focused = rule('.composer:focus-within')
  assert.ok(focused, 'the control failed: the chat box has no focus rule')
  assert.ok(!/outline|border-width|border:/.test(focused), 'Clicking into the chat box draws a thick outline or a heavier border: ' + focused)
  assert.match(focused, /box-shadow:[\s\S]*rgba\(var\(--theme-rgb\), 0\.[0-3]\d*\)/, 'Clicking into the chat box does not keep a faint glow in the chosen color: ' + focused)
  assert.match(rule('.composer') ?? '', /border: 1px solid var\(--edge-blue\)/, 'The chat box line is not the thin line in the chosen color')
  assert.match(rule('.composer__input') ?? '', /outline: none/, 'the control failed: the chat box field draws its own outline')
  assert.match(rule('.rail__stars') ?? '', /color: var\(--star\)/, 'The circle of stars beside Resolute does not take the chosen color')
  const colorsModule = harness.load(path.join(harness.src, 'colors.ts'), { globals: { document: { documentElement: { dataset: {} } } } })
  const ids = colorsModule.COLORS.map(one => one.id)
  assert.equal(JSON.stringify(ids), JSON.stringify(['blue', 'orange', 'green', 'red', 'tan', 'yellow']), 'The color presets are not the six presets, blue first')
  assert.equal(colorsModule.DEFAULT_COLOR, 'blue', 'Blue is not the color used until another is picked')
  for (const id of ids.slice(1)) {
    for (const selector of [":root[data-color='" + id + "']", ":root[data-theme='light'][data-color='" + id + "']"]) {
      const block = rule(selector)
      assert.ok(block, 'The ' + id + ' preset is not drawn: no ' + selector)
      for (const name of ['--star', '--edge-blue', '--theme-rgb', '--edge-glow', '--dock-glow']) assert.ok(block.includes(name + ':'), selector + ' does not set ' + name)
    }
  }
  const schema = fs.readFileSync(path.join(__dirname, '../../crates/resolute/src/config/schema.rs'), 'utf8')
  const declared = /pub static COLORS: &\[&str\] = &\[([^\]]*)\]/.exec(schema)
  assert.ok(declared, 'the daemon declares no list of colors for display.color')
  assert.equal(JSON.stringify(declared[1].split(',').map(one => one.trim().replace(/"/g, '')).filter(Boolean)), JSON.stringify(ids), 'The page offers colors the daemon does not accept, or the other way round')

  const states = ['', '', true, '', '', 'dashboard', '', true, '']
  let current = hooks(states)
  const h = { react: { useState: initial => current.react.useState(initial), useRef: initial => current.react.useRef(initial), useId: () => 'field', useCallback: value => value, useMemo: value => value(), useEffect: effect => current.react.useEffect(effect) } }
  let save = null
  const written = []
  const document = { documentElement: { dataset: {} } }
  const general = harness.load(path.join(harness.src, 'components/SettingsGeneral.tsx'), {
    level: 'admin',
    globals: { window: { dispatchEvent() {}, addEventListener() {}, removeEventListener() {} }, document },
    imports: {
      react: h.react, 'react/jsx-runtime': jsx,
      './CouldNotRead': { CouldNotRead: 'read-error' }, './Reading': { Reading: 'reading' }, '../reachable': { useTimesReached: () => 0 },
      './Switch': { default: 'switch' }, './RestartNotice': { default: function RestartNotice() {} },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register(saving) { save = saving; return () => {} } }) },
      './SettingsFields': { ...fields, writeSettings: async (changed, inUse) => { written.push({ changed, inUse }) } },
    },
  })
  const render = () => { current = hooks(states); return nodes(general.default()) }
  const radios = () => render().filter(node => node.props?.role === 'radio')
  const drawn = radios()
  assert.equal(JSON.stringify(drawn.map(node => node.props['aria-label'])), JSON.stringify(['Blue', 'Orange', 'Green', 'Red', 'Tan', 'Yellow']), 'Settings > General does not offer the six colors by name')
  assert.equal(JSON.stringify(drawn.map(node => node.props['aria-checked'])), JSON.stringify([true, false, false, false, false, false]), 'Blue is not the color shown as chosen when none is set')
  drawn[1].props.onClick()
  assert.equal(states[9], 'orange', 'the control failed: picking Orange was not held')
  const again = radios()
  assert.equal(again[1].props['aria-checked'], true, 'The color just picked is not shown as chosen')
  render()
  for (const effect of current.effects) { try { effect() } catch (err) { void err } }
  assert.equal(typeof save, 'function', 'the control failed: the General panel registered no save')
  await save()
  const sent = written[written.length - 1]
  assert.equal(sent.changed['display.color'], 'orange', 'Saving after picking Orange does not store display.color = orange: ' + JSON.stringify(sent.changed))
  assert.equal(document.documentElement.dataset.color, 'orange', 'Saving a color does not recolor the page until a reload')
  const page = { documentElement: { dataset: {} } }
  const applied = harness.load(path.join(harness.src, 'colors.ts'), { globals: { document: page } })
  applied.showColor('purple')
  assert.equal(page.documentElement.dataset.color, 'blue', 'A color the page does not know is applied as given instead of blue')
  const app = fs.readFileSync(path.join(harness.src, 'App.tsx'), 'utf8')
  assert.match(app, /readSettings\(\[[^\]]*'display\.color'/, 'The page does not read the chosen color when it opens')
  assert.match(app, /showColor\(held\['display\.color'\]/, 'The page reads the chosen color and does not apply it')
  console.log('PASS colors: the chat box keeps its thin line and a faint glow in the chosen color when clicked into (no outline); six presets, blue by default, each drawn in both themes and accepted by the daemon; Settings > General picks, saves and applies one')
}

async function secretRestart() {
  const given = process.env.RESOLUTE_SECRET_REPLIES
  assert.ok(given, 'This case reads the secret.set reply a real daemon gave, and was run without it')
  const replies = JSON.parse(given)
  const key = Object.keys(replies).find(one => replies[one].daemon_restart === true)
  assert.ok(key, 'The daemon gave no secret save that waits for a restart: ' + given)
  const live = { reply: async request => request.type === 'secret.set' ? replies[request.key] : {} }
  const written = load('SettingsFields.ts', { '../daemon': live })
  let told = 0
  written.onRestartWaits(() => { told++ })
  await written.writeSecrets({ [key]: 'a new token' }, {})
  assert.equal(written.waitsForRestart(key), true, 'A token the daemon said waits for a restart was saved and the page was not told')
  assert.equal(told, 1, 'The page was told of a change in what waits for a restart a number of times other than once')
  const notice = load('RestartNotice.tsx', { react: { useSyncExternalStore: (subscribe, snapshot) => snapshot() }, 'react/jsx-runtime': jsx, './SettingsFields': written })
  const beside = notice.default({ setting: key })
  assert.ok(beside, key + ' was saved, the daemon said it waits for a restart, and the page showed nothing beside it')
  assert.equal(beside.props.children, restartTextFor(replies[key]), 'the notice does not say what the daemon said it will do with the restart: ' + JSON.stringify(replies[key]))
  const panel = load('SettingsConfigurations.tsx', {
    react: hooks([]).react, 'react/jsx-runtime': jsx,
    './CouldNotRead': { CouldNotRead: 'read-error' }, './Reading': { Reading: 'reading' }, '../reachable': { useTimesReached: () => 0 },
    './RestartNotice': { default: 'notice' }, '../fontProbe': { availableFonts: () => [] },
    '../daemon': { reply: async () => ({}) },
    './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() {} }) }, './SettingsFields': written,
  }, 'exports.PlatformsSetting = PlatformsSetting; exports.Field = Field')
  const tokens = nodes(panel.PlatformsSetting()).filter(node => node.type === panel.Field && /token/.test(node.props.label))
  assert.equal(tokens.length, 4, 'The platforms section draws ' + tokens.length + ' token fields')
  for (const field of tokens) assert.ok(/^platforms\.[a-z]+\.(token|app_token)$/.test(field.props.setting ?? ''), field.props.label + ' has no restart notice beside it, so a save that waits for a restart says nothing there')
  console.log('PASS secretRestart: ' + key + ' saved as a secret says it waits for a restart, and each of the ' + tokens.length + ' token fields carries its notice')
}

async function unanswered() {
  const said = 'A Telegram token is configured, but no installed agent names this bot and `agent_runtime.answers_messages` is unset, so nothing is connected to it.'
  const daemon = { reply: async request => request.type === 'agents' ? { agents: [], unreadable: [], whole: true, platforms: [], unanswered: [said] } : {} }
  const fields = load('SettingsFields.ts', { '../daemon': daemon })
  const states = []
  const render = () => {
    const h = hooks(states)
    const panel = load('SettingsConfigurations.tsx', {
      react: h.react, 'react/jsx-runtime': jsx,
      './CouldNotRead': { CouldNotRead: 'read-error' }, './Reading': { Reading: 'reading' }, '../reachable': { useTimesReached: () => 0 },
      './RestartNotice': { default: 'notice' }, '../fontProbe': { availableFonts: () => [] },
      '../daemon': daemon,
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register() {} }) }, './SettingsFields': fields,
    }, 'exports.PlatformsSetting = PlatformsSetting; exports.Field = Field')
    return { tree: panel.PlatformsSetting(), effects: h.effects }
  }
  const first = render()
  for (const effect of first.effects) effect()
  for (let turn = 0; turn < 5; turn += 1) await new Promise(resolve => setImmediate(resolve))
  const words = node => node === null || node === undefined || typeof node === 'boolean' ? '' : typeof node === 'string' ? node : Array.isArray(node) ? node.map(words).join('') : words(node.props?.children)
  const alerts = nodes(render().tree).filter(node => node.props?.role === 'alert')
  const lines = alerts.map(words)
  const plain = said.replace(/`/g, '')
  assert.ok(lines.some(line => line === plain), 'a token no installed agent answers is not said on the Platforms settings: ' + JSON.stringify(lines.slice(0, 12)))
  assert.ok(alerts.some(node => nodes(node).some(child => child.type === 'code')), 'the commands in the sentence are not drawn as code')
  console.log('PASS unanswered: the Platforms settings say when a configured bot token is answered by no agent')
}

const cases = { colors, ownSave, underneath, deltas, provider, footer, selection, inFlight, backend, calendar, calendarPicker, automationSchedule, stubs, yourOwn, restartNotice, secretRestart, unanswered }
Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
