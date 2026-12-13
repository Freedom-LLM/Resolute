const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const rows = [
  { id: 'first-run/model', name: 'First run model', backend: 'custom', window: 1000 },
  { id: 'store/model', name: 'Store model', backend: 'openai', window: 2000 },
]

let changedTimes = 0
const listening = []
const told = message => { for (const listener of [...listening]) listener(message) }

function picker(answers, session = null) {
  const sent = []
  const daemon = {
    reply: async request => {
      sent.push(request)
      return answers(request)
    },
    watch: listener => {
      listening.push(listener)
      return () => { listening.splice(listening.indexOf(listener), 1) }
    },
  }
  const module = harness.load(path.join(harness.src, 'components/ModelSelect.tsx'), {
    level: 'admin',
    globals: { document: { addEventListener() {}, removeEventListener() {}, activeElement: null }, Number, String, Array, Error, Promise, Object },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => changedTimes },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './Icons': { ChevronIcon: 'chevron', CheckIcon: 'check' },
    },
  })
  const props = { session, drivable: true, chosen: '', shown: [], onChoose: id => { props.chosen = id; props.shown.push(id) } }
  return { mounted: mount(module.default, props), props, sent }
}

const open = tree => nodes(tree).find(node => node.type === 'button' && node.props['aria-haspopup'] === 'menu').props.onClick()
const items = tree => nodes(tree).filter(node => node.props.role === 'menuitemradio')
const marked = tree => items(tree).filter(node => node.props['aria-checked'] === true).map(node => textOf(node))
const trigger = tree => textOf(nodes(tree).find(node => node.type === 'button' && node.props['aria-haspopup'] === 'menu'))
const alerts = tree => nodes(tree).filter(node => node.props.role === 'alert').map(node => textOf(node))
const addEntry = tree => nodes(tree).find(node => node.props.role === 'menuitem' && textOf(node).includes('OpenRouter'))
const addForm = tree => nodes(tree).find(node => node.type === 'form')
const addInput = tree => nodes(tree).find(node => node.type === 'input' && node.props.list !== undefined || node.type === 'input' && node.props.placeholder === 'Model id')
const defaultSelect = tree => nodes(tree).find(node => node.type === 'select')

function aSession(onSwitch, more = [], canServe = null) {
  const served = { model: 'store/model' }
  const listed = [...rows, ...more]
  const shown = picker(request => {
    if (request.type === 'models') return { chosen: 'first-run/model', models: listed, problems: [] }
    if (request.type === 'status') return { session_id: 'live-one', model: served.model, state: 'idle', ...(canServe === null ? {} : { can_serve: canServe }) }
    if (request.type === 'model.set') return onSwitch(request, served)
    throw new Error('the picker sent ' + request.type + ', which a session picker has no reason to send')
  }, 'live-one')
  return { shown, served, listed }
}

function ruleBody(styles, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const found = new RegExp('(^|\\n|,)\\s*' + escaped + '\\s*(,[^{]*)?\\{([^}]*)\\}').exec(styles)
  return found ? found[3] : null
}

function fitsAPhone() {
  const styles = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const phone = /@media \(max-width: 640px\) \{([\s\S]*?)\n\}/.exec(styles)
  assert.ok(phone, 'the control failed: the stylesheet has no phone-width rule')
  const missing = []
  if (!/overflow-wrap:\s*anywhere/.test(ruleBody(styles, '.modelSelect__said') ?? '')) missing.push('.modelSelect__said: a refusal or an add note naming a long id or path runs past a phone\'s edge')
  if (!/position:\s*static/.test(ruleBody(phone[1], '.modelSelect') ?? '')) missing.push('.modelSelect at phone width: the menu is pinned to the button and opens past the screen')
  if (!/left:\s*0/.test(ruleBody(phone[1], '.modelSelect .menu--up') ?? '')) missing.push('.modelSelect .menu--up at phone width: the menu keeps its desktop width and position')
  assert.deepEqual(missing, [], 'At phone width the model picker does not fit:\n' + missing.join('\n'))
  console.log('PASS phonewidth: at phone width the model menu spans the composer and long ids break')
}

async function sessionRows() {
  const listedFor = aSession(() => ({}))
  let tree = await listedFor.shown.mounted.settle()
  assert.equal(listedFor.shown.props.chosen, 'store/model', 'a session picker shows a model other than the one the session serves: ' + listedFor.shown.props.chosen)
  open(tree)
  tree = await listedFor.shown.mounted.settle()
  assert.equal(JSON.stringify(items(tree).map(node => textOf(node))), JSON.stringify(['First run model', 'Store model']), 'the menu is not the list the daemon answered: ' + JSON.stringify(items(tree).map(textOf)))
  assert.equal(JSON.stringify(marked(tree)), JSON.stringify(['Store model']), 'the mark is not on the model the session serves: ' + JSON.stringify(marked(tree)))
  console.log('PASS session list: the menu is the daemon\'s list and the mark is the model the session serves')

  const unsaid = aSession(() => ({}))
  delete unsaid.shown.props.drivable
  tree = await unsaid.shown.mounted.settle()
  open(tree)
  tree = await unsaid.shown.mounted.settle()
  assert.ok(items(tree).length > 0 && items(tree).every(node => node.props.disabled === true), 'a session picker whose caller did not say the page drives the session offers a switch: ' + JSON.stringify(items(tree).map(node => node.props.disabled)))
  console.log('PASS unsaid: a session picker not told the page drives the session offers no switch')

  let release
  const switched = aSession((request, served) => new Promise(resolve => {
    release = () => {
      const previous = served.model
      served.model = 'served/model'
      resolve({ session_id: request.session_id, model: served.model, previous, changed: true })
    }
  }), [{ id: 'served/model', name: 'Served model', backend: 'custom', window: 1000 }])
  tree = await switched.shown.mounted.settle()
  open(tree)
  tree = await switched.shown.mounted.settle()
  items(tree).find(node => textOf(node).startsWith('First run model')).props.onClick()
  tree = await switched.shown.mounted.settle()
  const asked = switched.shown.sent.filter(request => request.type === 'model.set' || request.type === 'setting.set')
  assert.equal(JSON.stringify(asked), JSON.stringify([{ type: 'model.set', session_id: 'live-one', model: 'first-run/model' }]), 'a pick in a session sends something other than model.set for that session: ' + JSON.stringify(asked))
  assert.equal(JSON.stringify(switched.shown.props.shown), JSON.stringify(['store/model']), 'the page showed a model the daemon had not confirmed: ' + JSON.stringify(switched.shown.props.shown))
  assert.ok(trigger(tree).startsWith('Store model'), 'the button names the new model before the daemon confirmed: ' + trigger(tree))
  release()
  tree = await switched.shown.mounted.settle()
  assert.equal(JSON.stringify(switched.shown.props.shown), JSON.stringify(['store/model', 'served/model']), 'the page showed a model other than the ones the daemon said the session serves: ' + JSON.stringify(switched.shown.props.shown))
  assert.ok(trigger(tree).startsWith('Served model'), 'the button does not name the model the daemon confirmed: ' + trigger(tree))
  console.log('PASS switch: model.set goes to the session and the page shows the model the daemon confirmed, only once it has')

  const reason = 'first-run/model is not a model this session can serve.'
  const refused = aSession(() => { throw new Error(reason) })
  tree = await refused.shown.mounted.settle()
  open(tree)
  tree = await refused.shown.mounted.settle()
  items(tree).find(node => textOf(node).startsWith('First run model')).props.onClick()
  tree = await refused.shown.mounted.settle()
  assert.ok(alerts(tree).includes(reason), 'a refused switch does not show the daemon\'s reason: ' + JSON.stringify(alerts(tree)))
  assert.equal(JSON.stringify(refused.shown.props.shown), JSON.stringify(['store/model']), 'a refused switch moved the chosen model: ' + JSON.stringify(refused.shown.props.shown))
  open(tree)
  tree = await refused.shown.mounted.settle()
  assert.equal(JSON.stringify(marked(tree)), JSON.stringify(['Store model']), 'after a refusal the mark left the model the session still serves: ' + JSON.stringify(marked(tree)))
  const reads = refused.shown.sent.filter(request => request.type === 'models').length
  changedTimes += 1
  tree = await refused.shown.mounted.settle()
  assert.ok(refused.shown.sent.filter(request => request.type === 'models').length > reads, 'the control failed: a change to the model store did not read the list again')
  assert.ok(alerts(tree).includes(reason), 'a refused switch loses its reason as soon as the model list is read again (an add elsewhere, a page reached again): ' + JSON.stringify(alerts(tree)))
  console.log('PASS refusal: the reason is shown, stays shown when the list is read again, and the old model stays selected')

  const composer = aSession(() => ({}))
  tree = await composer.shown.mounted.settle()
  open(tree)
  tree = await composer.shown.mounted.settle()
  assert.ok(items(tree).length > 0, 'the control failed: the composer menu offers no model')
  assert.equal(addEntry(tree), undefined, 'the composer menu offers adding a model by id: ' + JSON.stringify(nodes(tree).filter(node => node.props.role === 'menuitem').map(textOf)))
  assert.equal(addForm(tree), undefined, 'the composer draws an add form')
  assert.equal(nodes(tree).find(node => node.type === 'input'), undefined, 'the composer draws a field to type a model id into')
  assert.deepEqual(composer.shown.sent.filter(request => !['models', 'status'].includes(request.type)), [], 'the composer asked the daemon for something other than its models and the session: ' + JSON.stringify(composer.shown.sent))
  console.log('PASS composer: the chat window chooses among configured models and offers no add, no catalog and no setup')
}

async function queuedLands() {
  const queued = 'Session live-one is in a turn and reads what it is sent between turns, so `/model first-run/model` is queued and lands when this turn ends. It serves store/model until then.'
  const held = aSession(() => { throw new Error(queued) })
  let tree = await held.shown.mounted.settle()
  open(tree)
  tree = await held.shown.mounted.settle()
  items(tree).find(node => textOf(node).startsWith('First run model')).props.onClick()
  tree = await held.shown.mounted.settle()
  assert.ok(alerts(tree).includes(queued), 'the control failed: the queued answer is not shown: ' + JSON.stringify(alerts(tree)))
  held.served.model = 'first-run/model'
  told({ type: 'event', session_id: 'live-one', event: { type: 'model_change' } })
  tree = await held.shown.mounted.settle()
  assert.equal(held.shown.props.chosen, 'first-run/model', 'the control failed: the page did not follow the switch once it landed')
  const stale = alerts(tree).filter(text => text.includes('is queued'))
  assert.deepEqual(stale, [], 'a queued switch that has landed still shows its notice, naming the model the session no longer serves: ' + JSON.stringify(stale))
  console.log('PASS queuedlands: a queued switch\'s notice goes once the switch lands and the page names the new model')
}

async function lateModel() {
  const late = aSession(() => { throw new Error('the page sent a switch to a model the session cannot serve') }, [{ id: 'late/model', name: 'Late model', backend: 'openai', window: 0 }], ['first-run/model', 'store/model'])
  let tree = await late.shown.mounted.settle()
  open(tree)
  tree = await late.shown.mounted.settle()
  const offered = items(tree).find(node => textOf(node).startsWith('Late model'))
  const served = items(tree).find(node => textOf(node).startsWith('First run model'))
  assert.ok(offered && served, 'the control failed: the menu does not list both models: ' + JSON.stringify(items(tree).map(textOf)))
  assert.equal(served.props.disabled, false, 'the control failed: a model the session can serve is not offered')
  assert.equal(offered.props.disabled, true, 'the picker offers a running session a model it cannot serve, which the daemon then refuses: ' + textOf(offered))
  assert.ok(textOf(offered).includes('added after this session started'), 'a model the session cannot serve is not marked as added after it started: ' + textOf(offered))
  console.log('PASS latemodel: a model added after the session started is shown but not offered, and says why')
}

const LISTED = [
  { id: 'deepseek/deepseek-chat-v3', name: 'DeepSeek: V3', window: 163840 },
  { id: 'meta-llama/llama-3.3-70b-instruct:free', name: 'Llama 3.3 70B (free)', window: 131072 },
]

async function emptyNamesSettings() {
  const fresh = picker(request => {
    if (request.type === 'models') return { chosen: '', models: [], problems: [] }
    throw new Error('the picker sent ' + request.type + ', which this test has no answer for')
  })
  let tree = await fresh.mounted.settle()
  open(tree)
  tree = await fresh.mounted.settle()
  const empty = nodes(tree).filter(node => node.type === 'p').map(node => textOf(node)).find(text => text.startsWith('No model is set up yet'))
  assert.ok(empty, 'the control failed: a menu with no model says nothing about it')
  assert.ok(empty.includes('Settings > Providers'), 'a menu with no model does not name where models are added: ' + empty)
  assert.ok(!empty.includes('OpenRouter') && !empty.includes('resolute models'), 'a menu with no model sends the owner somewhere other than Settings > Providers: ' + empty)
  console.log('PASS emptynames: a composer with no model names Settings > Providers')
}

function providerModels(answers, { provider = 'openrouter', label = 'OpenRouter', level = () => 'admin' } = {}) {
  const sent = []
  const module = harness.load(path.join(harness.src, 'components/SettingsModels.tsx'), {
    level,
    globals: { Number, String, Array, Error, Promise, Object },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async request => { sent.push(request); return answers(request) }, watch: () => () => {} },
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => changedTimes },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  return { mounted: mount(module.default, { provider, label }), sent }
}

function aStore(catalog) {
  const config = { starting_model: 'store/model' }
  const listed = [...rows]
  return {
    config,
    listed,
    answers: request => {
      if (request.type === 'models') return { chosen: config.starting_model, models: listed, problems: [] }
      if (request.type === 'model.catalog') return catalog(request)
      if (request.type === 'setting.set') { config[request.key] = request.value; return { key: request.key, daemon_restart: false } }
      if (request.type === 'model.add') {
        listed.push({ id: request.id, name: request.id, backend: request.provider, window: 0 })
        return { id: request.id, said: 'Added `' + request.id + '`.\nwindow: placeholder', models: { chosen: config.starting_model, models: listed, problems: [] } }
      }
      throw new Error('Providers sent ' + request.type + ', which this test has no answer for')
    },
  }
}

async function providersDefault() {
  const store = aStore(() => ({ provider: 'openrouter', models: LISTED }))
  const shown = providerModels(store.answers)
  let tree = await shown.mounted.settle()
  const configured = nodes(tree).filter(node => node.type === 'li').map(textOf)
  assert.deepEqual(configured, ['First run modelcustom', 'Store modeldefault · openai'], 'Providers does not list the configured models, the default marked: ' + JSON.stringify(configured))
  const select = defaultSelect(tree)
  assert.ok(select, 'Providers has no Default model select')
  assert.equal(select.props.value, 'store/model', 'the Default model select does not show the model sessions start on: ' + select.props.value)
  const options = nodes(select).filter(node => node.type === 'option').map(node => node.props.value)
  assert.deepEqual(options, ['first-run/model', 'store/model'], 'the Default model select does not offer the configured models: ' + JSON.stringify(options))
  select.props.onChange({ target: { value: 'first-run/model' } })
  tree = await shown.mounted.settle()
  const written = shown.sent.filter(request => request.type === 'setting.set')
  assert.equal(JSON.stringify(written), JSON.stringify([{ type: 'setting.set', key: 'starting_model', value: 'first-run/model' }]), 'choosing the default writes something other than the model sessions start on: ' + JSON.stringify(written))
  assert.equal(defaultSelect(tree).props.value, 'first-run/model', 'the default the daemon took is not shown')
  const list = nodes(tree).find(node => node.type === 'datalist')
  assert.ok(list, 'Providers does not offer the models the provider in use lists')
  assert.deepEqual(nodes(list).filter(node => node.type === 'option').map(node => node.props.value), LISTED.map(row => row.id), 'the ids offered are not the ones the provider lists')
  assert.ok(textOf(tree).includes('2 listed by OpenRouter'), 'how many models the provider lists is not said: ' + textOf(tree))
  console.log('PASS providersdefault: Providers lists the configured models and the provider\'s, and Default model writes starting_model')
}

async function providersAdd() {
  const store = aStore(() => ({ provider: 'openrouter', models: LISTED }))
  const shown = providerModels(store.answers)
  let tree = await shown.mounted.settle()
  for (const bad of ['', 'glm-5.3', 'z-ai/glm 5.3', ' z-ai/glm-5.3', '/z-ai/glm-5.3', 'z-ai//glm-5.3', 'z-ai/../glm', 'z-ai/./glm', '--id', 'a\\b/c', 'a/b/c/d/e', 'z-ai/glm\u0007']) {
    addInput(tree).props.onChange({ target: { value: bad } })
    tree = await shown.mounted.settle()
    addForm(tree).props.onSubmit({ preventDefault() {} })
    tree = await shown.mounted.settle()
    assert.equal(alerts(tree).length, 1, 'the id ' + JSON.stringify(bad) + ' was not refused on the page: ' + JSON.stringify(alerts(tree)))
  }
  assert.equal(shown.sent.filter(request => request.type === 'model.add').length, 0, 'an id the page should refuse was sent: ' + JSON.stringify(shown.sent.filter(request => request.type === 'model.add')))
  addInput(tree).props.onChange({ target: { value: 'someone/unlisted-model' } })
  tree = await shown.mounted.settle()
  addForm(tree).props.onSubmit({ preventDefault() {} })
  tree = await shown.mounted.settle()
  const adds = shown.sent.filter(request => request.type === 'model.add')
  assert.equal(JSON.stringify(adds), JSON.stringify([{ type: 'model.add', provider: 'openrouter', id: 'someone/unlisted-model' }]), 'a good id is not sent as model.add for the provider in use: ' + JSON.stringify(adds))
  const note = nodes(tree).find(node => node.props.role === 'status' && textOf(node).startsWith('Added `someone/unlisted-model`'))
  assert.ok(note, 'what the daemon said about the add is not shown: ' + textOf(tree))
  const styles = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const kept = String(note.props.className ?? '').split(' ').filter(name => name.length > 0).some(name => new RegExp('\\.' + name + '\\s*\\{[^}]*white-space:\\s*pre-line').test(styles))
  assert.ok(kept, 'the daemon\'s answer to an add is a block of lines and is drawn as one run-on paragraph: ' + note.props.className)
  assert.equal(addInput(tree).props.value, '', 'the id field keeps the id after the daemon added it')
  assert.ok(nodes(tree).filter(node => node.type === 'li').map(textOf).some(text => text.startsWith('someone/unlisted-model')), 'the added model is not listed after the add')
  assert.ok(nodes(defaultSelect(tree)).some(node => node.type === 'option' && node.props.value === 'someone/unlisted-model'), 'the added model cannot be chosen as the default')
  assert.equal(shown.sent.filter(request => request.type === 'setting.set').length, 0, 'adding a model made it the default')

  const own = aStore(() => ({ provider: 'local', models: [] }))
  const local = providerModels(own.answers, { provider: 'local', label: 'Local' })
  tree = await local.mounted.settle()
  addInput(tree).props.onChange({ target: { value: 'qwen3:8b' } })
  tree = await local.mounted.settle()
  addForm(tree).props.onSubmit({ preventDefault() {} })
  tree = await local.mounted.settle()
  assert.equal(JSON.stringify(local.sent.filter(request => request.type === 'model.add')), JSON.stringify([{ type: 'model.add', provider: 'local', id: 'qwen3:8b' }]), 'an id for a provider other than OpenRouter is held to OpenRouter\'s shape or sent for another provider')

  const unread = aStore(() => { throw new Error('https://openrouter.ai/api/v1 did not answer with its model list: timed out.') })
  const offline = providerModels(unread.answers)
  tree = await offline.mounted.settle()
  const why = nodes(tree).filter(node => node.props.role === 'status').map(textOf).join(' ')
  assert.ok(why.includes('did not answer with its model list'), 'a list that could not be read is not said: ' + why)
  assert.equal(nodes(tree).find(node => node.type === 'datalist'), undefined, 'the control failed: a list that was not read offered ids')
  addInput(tree).props.onChange({ target: { value: 'deepseek/deepseek-chat-v3' } })
  tree = await offline.mounted.settle()
  addForm(tree).props.onSubmit({ preventDefault() {} })
  tree = await offline.mounted.settle()
  assert.ok(offline.sent.some(request => request.type === 'model.add'), 'a list that could not be read stopped the add')

  const writing = providerModels(aStore(() => ({ provider: 'openrouter', models: LISTED })).answers, { level: () => 'write' })
  tree = await writing.mounted.settle()
  assert.ok(writing.sent.some(request => request.type === 'models'), 'the control failed: a page at Write did not read the configured models')
  assert.equal(writing.sent.filter(request => request.type === 'model.catalog').length, 0, 'a page at Write asked for the Admin-only provider list')
  assert.equal(addInput(tree).props.disabled, true, 'a page at Write is offered adding a model')
  assert.equal(defaultSelect(tree).props.disabled, true, 'a page at Write is offered choosing the default model')
  console.log('PASS providersadd: Providers adds a model by id for the provider in use, refuses a bad id before sending, and says when the list could not be read')
}

async function openRouterOneLine() {
  const routed = [
    { id: 'z-ai/glm-5.3', name: 'z-ai/glm-5.3', backend: 'openai_compat', window: 1048576 },
    { id: 'meta-llama/llama-4-maverick:free', name: 'meta-llama/llama-4-maverick:free', backend: 'openai_compat', window: 1000 },
    { id: 'openai/gpt-oss-120b', name: 'openai/gpt-oss-120b', backend: 'openai_compat', window: 1000 },
    { id: 'local/sample', name: 'Sample from its manifest', backend: 'ollama', window: 1000 },
  ]
  const shown = picker(request => {
    if (request.type === 'models') return { chosen: 'z-ai/glm-5.3', models: routed, problems: [] }
    return {}
  })
  let tree = await shown.mounted.settle()
  assert.equal(trigger(tree), 'Z.ai: GLM 5.3 · Configured', 'The picker does not name an OpenRouter model as "Z.ai: GLM 5.3": ' + trigger(tree))
  open(tree)
  tree = await shown.mounted.settle()
  const listed = items(tree).map(node => textOf(node))
  assert.equal(JSON.stringify(listed), JSON.stringify(['Z.ai: GLM 5.3', 'Meta: Llama 4 Maverick (free)', 'OpenAI: GPT OSS 120b', 'Sample from its manifest']), 'An OpenRouter model is not one line "Maker: Model", or a manifest\'s own name was rewritten: ' + JSON.stringify(listed))
  assert.ok(!JSON.stringify(listed).includes('openai_compat') && !textOf(tree).includes('openai_compat') && !textOf(tree).includes('ollama'), 'The picker shows backend text: ' + textOf(tree))
  const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  assert.match(css, /\n\.modelBtn \{[^}]*white-space: nowrap;/, 'The picker\'s name can wrap onto more lines')
  assert.match(css, /\n\.menuItem__name \{[^}]*white-space: nowrap;/, 'A model in the menu can wrap onto more lines')
  console.log('PASS openrouter: an OpenRouter model reads on one line as "Z.ai: GLM 5.3" in the picker and its menu, with no backend text')
}

async function main() {
  const config = { starting_model: 'store/model', 'model.id': 'first-run/model' }
  const shown = picker(request => {
    if (request.type === 'models') return { chosen: config.starting_model || config['model.id'], models: rows, problems: [] }
    config[request.key] = request.value
    return { key: request.key, daemon_restart: false }
  })
  let tree = await shown.mounted.settle()
  assert.equal(shown.props.chosen, 'store/model', 'the picker does not take the model the daemon says sessions start on')
  open(tree)
  tree = await shown.mounted.settle()
  assert.equal(JSON.stringify(marked(tree)), JSON.stringify(['Store model']), 'the chosen mark is not on the model the daemon named: ' + JSON.stringify(marked(tree)))
  console.log('PASS chosen: the mark follows the chosen model the daemon replied with')

  items(tree).find(node => textOf(node).startsWith('First run model')).props.onClick()
  tree = await shown.mounted.settle()
  const written = shown.sent.filter(request => request.type === 'setting.set')
  assert.equal(JSON.stringify(written), JSON.stringify([{ type: 'setting.set', key: 'starting_model', value: 'first-run/model' }]), 'a pick writes something other than the model sessions start on: ' + JSON.stringify(written))
  assert.equal(shown.props.chosen, 'first-run/model', 'a pick the daemon took is not shown as chosen')
  open(tree)
  tree = await shown.mounted.settle()
  assert.equal(JSON.stringify(marked(tree)), JSON.stringify(['First run model']), 'after a pick the mark is not where the daemon now says: ' + JSON.stringify(marked(tree)))
  console.log('PASS pick: a pick writes starting_model through setting.set and never model.id')
  fitsAPhone()
  await sessionRows()
  await queuedLands()
  await lateModel()
  await emptyNamesSettings()
  await providersDefault()
  await providersAdd()
  await openRouterOneLine()
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
