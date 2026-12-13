const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')
const ts = (() => {
  try {
    return require('../node_modules/typescript')
  } catch (err) {
    if (err.code !== 'MODULE_NOT_FOUND') throw err
    throw new Error('dashboard/node_modules/typescript is not there, and the page harness compiles the page with it. A fresh checkout does not carry the page\'s dependencies: crates/resolute/ops/build-dashboard.sh installs them, or run npm ci --ignore-scripts in dashboard/.')
  }
})()

const src = path.join(__dirname, '../src')

const compiled = new Map()

function compile(file) {
  const stamp = fs.statSync(file).mtimeMs
  const held = compiled.get(file)
  if (held !== undefined && held.stamp === stamp) return held.text
  const text = ts.transpileModule(fs.readFileSync(file, 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2022 },
  }).outputText
  compiled.set(file, { stamp, text })
  return text
}

function resolve(from, name) {
  const base = path.resolve(path.dirname(from), name)
  for (const candidate of [base + '.ts', base + '.tsx', base]) {
    if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) return candidate
  }
  return null
}

function exportsOf(file) {
  const compiled = compile(file)
  const names = new Set()
  for (const match of compiled.matchAll(/exports\.(\w+) = /g)) names.add(match[1])
  for (const match of compiled.matchAll(/Object\.defineProperty\(exports, "(\w+)"/g)) names.add(match[1])
  names.delete('__esModule')
  return names
}

function usedFrom(compiled, name) {
  const aliases = [...compiled.matchAll(/const (\w+) = require\("([^"]+)"\)/g)]
    .filter(match => match[2] === name)
    .map(match => match[1])
  const used = new Set()
  for (const alias of aliases) {
    for (const match of compiled.matchAll(new RegExp('\\b' + alias + '\\.(\\w+)', 'g'))) used.add(match[1])
  }
  return used
}

function shown(file) {
  return path.relative(src, file)
}

function withReactDefaults(react) {
  if (react === undefined || react === null || typeof react !== 'object') return react
  let ids = 0
  const defaults = {
    createContext: value => ({ Provider: 'provider', Consumer: 'consumer', value }),
    useContext: context => context.value,
    useId: () => 'id-' + (ids += 1),
    memo: component => component,
    forwardRef: component => component,
    Fragment: 'fragment',
    StrictMode: 'strict',
  }
  const out = { ...react }
  for (const [name, value] of Object.entries(defaults)) if (!(name in out)) out[name] = value
  return out
}

function load(file, { globals = {}, imports = {}, expose = '', loaded = new Map(), level } = {}) {
  const compiled = compile(file)
  if (level !== undefined) {
    for (const name of ['../daemon', './daemon']) {
      if (name in imports) imports = { ...imports, [name]: placeholders(path.join(src, 'daemon.ts'), imports[name]) }
    }
  }
  if ('react' in imports && !(imports.react && imports.react.__withDefaults)) {
    const react = withReactDefaults(imports.react)
    const useContext = react.useContext
    if (level !== undefined) react.useContext = context => context.displayName === 'PageLevel' ? (typeof level === 'function' ? level() : level) : useContext(context)
    imports = { ...imports, react: Object.assign(react, { __withDefaults: true }) }
  }
  const exports = {}
  loaded.set(file, exports)
  const require_ = name => {
    if (Object.prototype.hasOwnProperty.call(imports, name)) {
      const stub = imports[name]
      const target = name.startsWith('.') ? resolve(file, name) : null
      if (target !== null) {
        const real = exportsOf(target)
        const missing = [...usedFrom(compiled, name)].filter(key => real.has(key) && !(key in stub))
        if (missing.length > 0) {
          throw new Error(
            shown(file) + ' uses ' + missing.join(', ') + ' from ' + name +
            ', which the real module exports and this test\'s stub does not supply. Load the real module with real(), or add them to the stub.',
          )
        }
      }
      return stub
    }
    if (name.startsWith('.')) {
      const target = resolve(file, name)
      if (target !== null) {
        if (!loaded.has(target)) load(target, { globals, imports, loaded, level })
        return loaded.get(target)
      }
    }
    throw new Error(shown(file) + ' imports ' + name + ' and this test supplied nothing for it')
  }
  vm.runInNewContext(compiled + expose, { exports, require: require_, AbortController, TextDecoder, TextEncoder, URL, Error, Event: class {}, ...globals }, { timeout: 60000 })
  return exports
}

function placeholders(file, overrides = {}) {
  const out = {}
  for (const name of exportsOf(file)) {
    out[name] = (...args) => {
      throw new Error(shown(file) + '.' + name + ' was called with ' + JSON.stringify(args).slice(0, 80) + ' and this test did not supply it')
    }
  }
  return { ...out, ...overrides }
}

module.exports = { compile, exportsOf, load, placeholders, resolve, src, usedFrom }
