const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

async function returns(kind) {
  let exchanges = 0
  let streams = 0
  let opened = 0
  const gone = []
  let current = null
  let spare = 'launch'
  const window = { location: { hash: '#t=launch', pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout }
  const module = harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: { window, fetch: async (url, init) => {
      if (url === '/api/hello') {
        const asked = JSON.parse(init.body)
        if (asked.launch !== spare || (current !== null && asked.token !== current)) return { ok: false, status: 403, text: async () => JSON.stringify({ error: 'The page and its spare are required together.' }) }
        exchanges += 1
        current = 'token-' + exchanges
        spare = 'launch-' + exchanges
        return { ok: true, status: 200, text: async () => JSON.stringify({ token: current, launch: spare }) }
      }
      if (url === '/api/bye') { current = null; spare = null; return { ok: true } }
      if (url === '/api/stream') { streams += 1; return { ok: true, body: { getReader: () => ({ read: async () => ({ done: true }) }) } } }
      throw new Error('Unexpected request ' + url)
    } },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => '', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: () => '', shelvedSignInKey: async () => null, keepTheSignInKey() {}, signedHello: () => '' } },
  })
  await module.authorize()
  const held = module.currentToken()
  if (kind === 'renew') {
    await module.farewell()
    await assert.rejects(module.renew(held), /page and its spare/)
    assert.equal(module.currentToken(), null)
    console.log('PASS renew: an explicit bye withdraws the spare')
    return
  }
  await module.renew(held)
  module.stream({ onMessage() {}, onOpen: () => { opened += 1 }, onGone: (why, outcome) => gone.push({ why, outcome }) })
  await new Promise(resolve => setTimeout(resolve, 20))
  assert.equal(exchanges, 2, 'A returned page did not request a second exchange: ' + JSON.stringify(gone))
  assert.equal(streams, 1, 'The returned page never opened a stream')
  assert.equal(opened, 1, 'The returned page did not reach the daemon')
  assert.ok(!gone.some(one => one.outcome === 'stop'), 'The returned page permanently stopped: ' + JSON.stringify(gone))
  console.log('PASS ' + kind + ': a live renewal replaces the page and reaches a stream')
}
returns(process.argv[2] || 'stream').catch(error => { console.error(error); process.exitCode = 1 })
