const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, classed, mount } = require('./render.cjs')

const globals = { Number, String, Array, Math, Object, Promise, Error, JSON, Map, Set, Date }
const CJK = '漢字'.repeat(500)
const EMOJI = '😀'.repeat(10)
const BODIES = [
  [CJK, '1,000 characters, roughly 750 tokens'],
  [EMOJI, '10 characters, roughly 10 tokens'],
  ['plain words', '11 characters, roughly 2 tokens'],
]

function prompt() {
  const module = harness.load(path.join(harness.src, 'components/PromptEditor.tsx'), {
    level: 'admin',
    globals,
    imports: {
      react, 'react/jsx-runtime': jsx, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }),
      './ConfirmAction': { default: 'confirm' },
      './PromptIcons': { ICON_GROUPS: [], PROMPT_ICONS: [{ id: 'spark' }], PromptGlyph: 'glyph' },
      './PromptColors': { PROMPT_COLORS: [], normalizeHex: () => null, tileStyle: () => ({}) },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  return mount(module.default, { prompt: null, categories: [], onSave: async () => {}, onCancel() {} })
}

function automation() {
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
      '../daemon': { reply: () => new Promise(() => {}), store: () => new Promise(() => {}) },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  return mount(module.default, { automation: null, onSave: async () => {}, onCancel() {} })
}

async function counted(shown, id) {
  let tree = await shown.settle()
  const said = []
  for (const [body] of BODIES) {
    nodes(tree).find(node => node.type === 'textarea' && node.props.id === id).props.onChange({ target: { value: body } })
    tree = await shown.settle()
    said.push(classed(tree, 'editor__count').map(node => textOf(node).replace(/\s+/g, ' ').trim()).filter(line => line.includes('characters')).join(' | '))
  }
  return said
}

async function main() {
  const wanted = BODIES.map(([, line]) => line)
  const fromPrompt = await counted(prompt(), 'pe-body')
  assert.equal(JSON.stringify(fromPrompt), JSON.stringify(wanted), 'the prompt editor counts other than the daemon does: ' + JSON.stringify(fromPrompt))
  console.log('PASS prompt: a CJK body, an emoji and plain words are counted in code points and estimated as UTF-8 bytes over four')
  const fromAutomation = await counted(automation(), 'au-instructions')
  assert.equal(JSON.stringify(fromAutomation), JSON.stringify(wanted), 'the automation editor counts other than the daemon does: ' + JSON.stringify(fromAutomation))
  console.log('PASS automation: the same three bodies read the same in the automation editor')
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
