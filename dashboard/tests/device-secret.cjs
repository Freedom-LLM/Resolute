const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

const file = path.resolve(__dirname, '../src/deviceSecret.ts')

function withStorage(storage) {
  return harness.load(file, { level: 'admin', globals: { window: { localStorage: storage } } })
}

const kept = new Map()
const working = withStorage({
  getItem: name => (kept.has(name) ? kept.get(name) : null),
  setItem: (name, value) => kept.set(name, value),
  removeItem: name => kept.delete(name),
})
working.keepDevice('secret-for-this-device')
assert.equal(working.keptDevice(), 'secret-for-this-device', 'the control failed: a browser that keeps site data did not keep the device secret')

const refusing = withStorage({
  getItem: () => null,
  setItem: () => {
    throw new Error('SecurityError: The operation is insecure.')
  },
  removeItem: () => {},
})
assert.throws(
  () => refusing.keepDevice('secret-for-this-device'),
  error => /cannot stay paired/.test(error.message) && /Settings, Devices/.test(error.message) && !/SecurityError/.test(error.message),
  'a browser that keeps no site data was shown the browser\'s own error, or nothing, after the pairing was approved',
)
console.log('a device secret is kept where the browser keeps site data, and where it does not the page says so in words: 2 browsers')
