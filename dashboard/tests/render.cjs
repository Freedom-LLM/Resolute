const assert = require('node:assert/strict')

const state = { frame: null, frames: new Map(), dirty: false, pending: [], ids: 0 }

function slot(kind, make) {
  const at = state.frame.cursor++
  if (!(at in state.frame.slots)) state.frame.slots[at] = make()
  return state.frame.slots[at]
}
const changedDeps = (held, deps) => held === undefined || deps === undefined || deps.length !== held.length || deps.some((dep, i) => !Object.is(dep, held[i]))
const react = {
  createContext: value => {
    const context = { value }
    context.Provider = props => ({ type: 'context-provider', props: { context, ...props } })
    return context
  },
  useContext: context => context.value,
  useState: initial => {
    const held = slot('state', () => ({ value: typeof initial === 'function' ? initial() : initial }))
    return [held.value, next => { held.value = typeof next === 'function' ? next(held.value) : next; state.dirty = true }]
  },
  useRef: initial => slot('ref', () => ({ current: initial })),
  useCallback: (value, deps) => {
    const held = slot('callback', () => ({ value, deps }))
    if (changedDeps(held.deps, deps)) { held.value = value; held.deps = deps }
    return held.value
  },
  useMemo: (make, deps) => {
    const held = slot('memo', () => ({ value: make(), deps }))
    if (changedDeps(held.deps, deps)) { held.value = make(); held.deps = deps }
    return held.value
  },
  useId: () => slot('id', () => ({ id: ':r' + (++state.ids) + ':' })).id,
  useSyncExternalStore: (subscribe, snapshot) => {
    const held = slot('store', () => ({ unsubscribe: null, subscribe: null }))
    if (held.subscribe !== subscribe) {
      if (typeof held.unsubscribe === 'function') held.unsubscribe()
      held.subscribe = subscribe
      held.unsubscribe = subscribe(() => { state.dirty = true })
      state.frame.cleanups.push(() => { if (typeof held.unsubscribe === 'function') held.unsubscribe() })
    }
    return snapshot()
  },
  useEffect: (effect, deps) => {
    const held = slot('effect', () => ({ deps: undefined, cleanup: undefined, ran: false }))
    if (!held.ran || changedDeps(held.deps, deps)) {
      state.pending.push(() => {
        if (typeof held.cleanup === 'function') held.cleanup()
        held.cleanup = effect()
        held.deps = deps
        held.ran = true
      })
    }
  },
}
const element = (type, props, key) => (key === undefined ? { type, props } : { type, props, key })
const jsx = { jsx: element, jsxs: element, Fragment: 'fragment' }

function expand(node, key) {
  if (node === null || node === undefined || typeof node === 'boolean') return null
  if (typeof node !== 'object') return node
  if (Array.isArray(node)) return node.map((child, i) => expand(child, key + '.' + (child && child.key !== undefined ? child.key : child && child.props && child.props.key !== undefined ? child.props.key : i)))
  if (node.type === 'context-provider') {
    const held = node.props.context.value
    node.props.context.value = node.props.value
    try { return expand(node.props.children, key + '/context') } finally { node.props.context.value = held }
  }
  if (typeof node.type === 'function') {
    const id = key + '/' + (node.type.name || 'anon') + (node.key !== undefined ? '#' + node.key : '')
    let held = state.frames.get(id)
    if (!held) { held = { slots: [], key: id, cleanups: [] }; state.frames.set(id, held) }
    held.seen = true
    const outer = state.frame
    state.frame = held
    held.cursor = 0
    let out
    try { out = node.type(node.props) } finally { state.frame = outer }
    return expand(out, id)
  }
  const props = { ...node.props }
  if ('children' in props) props.children = expand(props.children, key)
  return { type: node.type, props }
}

function nodes(tree) {
  if (tree === null || typeof tree !== 'object') return []
  if (Array.isArray(tree)) return tree.flatMap(nodes)
  return [tree, ...nodes(tree.props.children)]
}
function textOf(tree) {
  if (tree === null || tree === undefined) return ''
  if (typeof tree !== 'object') return String(tree)
  if (Array.isArray(tree)) return tree.map(textOf).join('')
  return textOf(tree.props.children)
}
const classed = (tree, name) => nodes(tree).filter(node => typeof node.props.className === 'string' && node.props.className.split(' ').includes(name))
const button = (tree, text) => {
  const found = nodes(tree).filter(node => node.type === 'button' && textOf(node).trim() === text)
  assert.equal(found.length >= 1, true, 'No button reads "' + text + '"')
  assert.equal(found.length, 1, found.length + ' buttons read "' + text + '", so which one a person presses is not known: name the one meant by its place')
  const held = found[0]
  const onClick = held.props.onClick
  return { ...held, props: { ...held.props, onClick: (...args) => { assert.ok(!held.props.disabled, '"' + text + '" was pressed while it is disabled'); return onClick(...args) } } }
}

function unmountUnseen() {
  for (const [id, held] of [...state.frames]) {
    if (held.seen) continue
    for (const at in held.slots) {
      const one = held.slots[at]
      if (one && typeof one.cleanup === 'function' && 'ran' in one) one.cleanup()
    }
    for (const cleanup of held.cleanups) cleanup()
    state.frames.delete(id)
  }
}

function mount(component, props) {
  for (const held of state.frames.values()) held.seen = false
  unmountUnseen()
  state.pending = []
  let tree = null
  const settle = async () => {
    let quiet = 0
    for (let round = 0; round < 40 && quiet < 2; round++) {
      state.dirty = false
      for (const held of state.frames.values()) held.seen = false
      tree = expand({ type: component, props }, 'root')
      unmountUnseen()
      const effects = state.pending
      state.pending = []
      effects.forEach(run => run())
      await new Promise(resolve => setImmediate(resolve))
      await new Promise(resolve => setTimeout(resolve, 0))
      quiet = !state.dirty && effects.length === 0 ? quiet + 1 : 0
    }
    return tree
  }
  return { settle, get tree() { return tree } }
}

module.exports = { react, jsx, expand, nodes, textOf, classed, button, mount }
