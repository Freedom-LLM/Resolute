const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const file = path.resolve(__dirname, '../src/deviceSecret.ts')
for (const cause of ['QuotaExceededError', 'SecurityError']) {
  const kept = new Map([['unrelated', 'retained']])
  const loaded = harness.load(file, { level: 'admin', globals: { window: { localStorage: {
    getItem: key => kept.get(key) ?? null,
    setItem: () => { throw new Error(cause) },
    removeItem: key => kept.delete(key),
  } } } })
  assert.throws(() => loaded.keepDevice('probe'), error => {
    assert.match(error.message, /browser user/)
    assert.match(error.message, /storage/)
    assert.match(error.message, /operator/)
    assert.match(error.message, /resolute dashboard/)
    assert.doesNotMatch(error.message, /keeps no site data/)
    return true
  })
  assert.equal(loaded.keptDevice(), '')
  assert.equal(kept.get('unrelated'), 'retained')
}
const kept = new Map()
const control = harness.load(file, { level: 'admin', globals: { window: { localStorage: {
  getItem: key => kept.get(key) ?? null,
  setItem: (key, value) => kept.set(key, value),
} } } })
control.keepDevice('probe')
assert.equal(control.keptDevice(), 'probe')
console.log('storage refusal names a repair without assuming that no site data exists')
