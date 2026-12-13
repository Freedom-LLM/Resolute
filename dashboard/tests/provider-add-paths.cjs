const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

function load(file, reply, expose = '') {
  return harness.load(path.join(harness.src, 'components', file + '.tsx'), {
    level: 'admin', expose,
    globals: { window: { setTimeout, clearTimeout } },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply, watch: () => () => {} },
      '../reachable': { useTimesReached: () => 1 },
      '../changes': { useTimesChanged: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => work },
    },
  })
}

async function savedproviderid() {
  for (const available of [false, true]) {
    const sent = []
    const module = load('SettingsProviders', async message => {
      sent.push(message)
      if (message.type === 'model.catalog') {
        if (!available) throw new Error('Catalog unavailable')
        return { models: Array.from({ length: 53 }, (_, at) => ({ id: 'served-' + at })) }
      }
      return { said: 'Added' }
    }, '\nexports.served = ServedModels;')
    const view = mount(module.served, { saved: { chosen: 'ollama' } })
    let tree = await view.settle()
    const form = nodes(tree).find(node => node.type === 'form' && node.props['aria-label'] === 'Add model by id for saved provider')
    assert.ok(form, 'A saved provider has no direct add-by-id route')
    form.props.onSubmit({ preventDefault() {} })
    tree = await view.settle()
    assert.ok(!sent.some(message => message.type === 'model.add'), 'An empty id was submitted')
    if (available) {
      assert.equal(nodes(tree).filter(node => node.type === 'button' && textOf(node).startsWith('Add served-')).length, 50)
      assert.match(textOf(tree), /3 more/)
    } else assert.match(textOf(tree), /Catalog unavailable/)
    const input = nodes(form).find(node => node.type === 'input')
    input.props.onChange({ target: { value: 'manual-model' } })
    tree = await view.settle()
    const current = nodes(tree).find(node => node.type === 'form' && node.props['aria-label'] === 'Add model by id for saved provider')
    current.props.onSubmit({ preventDefault() {} })
    await view.settle()
    assert.deepEqual(JSON.parse(JSON.stringify(sent.filter(message => message.type === 'model.add'))), [{ type: 'model.add', provider: 'ollama', id: 'manual-model' }])
  }
  console.log('PASS savedproviderid: a saved provider adds by id with an unavailable catalog or more than 50 served models')
}

async function anyconfiguredprovider() {
  for (const initial of ['', 'openai']) {
    const sent = []
    const module = load('SettingsModels', async message => {
      sent.push(message)
      if (message.type === 'models') return { models: [], chosen: '' }
      if (message.type === 'model.catalog') return { models: [] }
      return { said: 'Added' }
    })
    const view = mount(module.default, { provider: initial, label: initial, providers: [{ key: 'openai', label: 'Remote provider' }, { key: 'ollama', label: 'Local provider' }] })
    let tree = await view.settle()
    const selector = nodes(tree).find(node => node.type === 'select' && node.props['aria-label'] === 'Provider for adding models')
    assert.ok(selector, 'Models cannot choose among configured providers without a default model')
    selector.props.onChange({ target: { value: 'ollama' } })
    tree = await view.settle()
    const input = nodes(tree).find(node => node.type === 'input' && node.props.placeholder === 'Model id')
    assert.ok(input, 'Models has no add form for the configured provider')
    input.props.onChange({ target: { value: 'manual-model' } })
    tree = await view.settle()
    nodes(tree).find(node => node.type === 'form' && node.props['aria-label'] === 'Add model').props.onSubmit({ preventDefault() {} })
    await view.settle()
    assert.deepEqual(JSON.parse(JSON.stringify(sent.filter(message => message.type === 'model.add'))), [{ type: 'model.add', provider: 'ollama', id: 'manual-model' }])
    assert.ok(!sent.some(message => message.type === 'setting.set'), 'Selecting an add provider changed the default model')
  }
  console.log('PASS anyconfiguredprovider: a fresh or different default does not hide the add form or choose the wrong provider')
}

const cases = { savedproviderid, anyconfiguredprovider }
assert.ok(process.argv[2] in cases, 'Name the behavior to exercise')
cases[process.argv[2]]().catch(error => { console.error(error); process.exitCode = 1 })
