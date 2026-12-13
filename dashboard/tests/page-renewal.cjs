const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

async function run() {
  let page = null
  let spare = 'initial-link'
  let exchanges = 0
  let byes = 0
  const window = { location: { hash: '#t=initial-link', pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout }
  const module = harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: { window, fetch: async (url, init) => {
      const response = (status, body) => ({ ok: status === 200, status, text: async () => JSON.stringify(body) })
      if (url === '/api/hello') {
        const asked = JSON.parse(init.body)
        if (asked.launch !== spare || (page !== null && asked.token !== page)) return response(403, { error: 'The page and its spare are required together.' })
        exchanges += 1
        page = 'page-' + exchanges
        spare = 'spare-' + exchanges
        return response(200, { token: page, launch: spare })
      }
      if (url === '/api/bye') {
        byes += 1
        if (init.headers['X-Resolute-Token'] === page) { page = null; spare = null }
        return response(200, { closed: true })
      }
      throw new Error('Unexpected request ' + url)
    } },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => '', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: () => '', shelvedSignInKey: async () => null, keepTheSignInKey() {}, signedHello: () => '' } },
  })
  await module.authorize()
  const first = module.currentToken()
  await Promise.all([module.renew(first), module.renew(first)])
  assert.equal(exchanges, 2, 'Concurrent renewals did not share one exchange')
  assert.equal(byes, 0, 'Renewal withdrew its spare before exchanging it')
  assert.equal(module.currentToken(), page, 'The page did not retain the replacement token')
  assert.notEqual(page, first, 'Renewal kept the old token')
  await module.farewell()
  assert.equal(byes, 1)
  assert.equal(page, null)
  await assert.rejects(module.renew(first), /page and its spare/, 'A page renewed after explicit closure')
  console.log('PASS renewal: one exchange replaces a live page; bye withdraws its spare')
}
async function device() {
  let page = null
  let exchanges = 0
  let byes = 0
  const window = { location: { hash: '', pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout }
  const module = harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: { window, fetch: async (url, init) => {
      const response = (status, body) => ({ ok: status === 200, status, text: async () => JSON.stringify(body) })
      if (url === '/api/hello') {
        assert.equal(JSON.parse(init.body).device, 'kept-device')
        if (page !== null) return response(503, { error: 'Every page slot is held.' })
        exchanges += 1
        page = 'paired-page-' + exchanges
        return response(200, { token: page })
      }
      if (url === '/api/bye') { byes += 1; page = null; return response(200, { closed: true }) }
      throw new Error('Unexpected request ' + url)
    } },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => 'kept-device', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: () => '', shelvedSignInKey: async () => null, keepTheSignInKey() {}, signedHello: () => '' } },
  })
  await module.authorize()
  await module.renew(module.currentToken())
  assert.equal(exchanges, 2)
  assert.equal(byes, 1, 'A paired device retained its old slot while signing in again')
  assert.equal(module.currentToken(), page)
  console.log('PASS device: paired-device renewal releases its old slot before signing in')
}
async function reloaded() {
  const noLink = 'Launch link: run `resolute dashboard` on the machine and open the full address, including `#t=`.'
  const arriving = navigation => harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: {
      window: { location: { hash: '', pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout },
      performance: { getEntriesByType: kind => kind === 'navigation' ? [{ type: navigation }] : [] },
      fetch: async url => {
        assert.equal(url, '/api/hello')
        return { ok: false, status: 403, text: async () => JSON.stringify({ error: noLink }) }
      },
    },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => '', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: () => '', shelvedSignInKey: async () => '', signedHello: async () => '', keepTheSignInKey: async () => {}, KEPT_IN_REACH: '', keepsTheSignInKeyOutOfReach: () => false } },
  })
  const opened = await arriving('navigate').authorize().then(() => 'signed in', error => error.message)
  assert.equal(opened, noLink, 'the control failed: an address opened without a link is not shown the daemon\'s own refusal')
  const said = await arriving('reload').authorize().then(() => 'signed in', error => error.message)
  assert.ok(!said.includes('open the full address, including'), 'a page that was reloaded is told its address was opened without its link, as if the owner had copied it wrong, though the reload is what dropped its sign-in: ' + said)
  assert.ok(/reload/i.test(said) && said.includes('resolute dashboard'), 'a page that was reloaded is not told the reload dropped its sign-in and how to open a new page: ' + said)
  console.log('PASS reloaded: a page reloaded without its sign-in is told the reload dropped it and how to open a new page')
}
async function enrolled() {
  const held = { kept: null, made: 0, keptAs: [] }
  const asked = []
  const secrets = (overrides = {}) => ({
    aPairingIsUnderWay: async () => false,
    pinnedIdentity: () => null,
    pinIdentity() {},
    keptDevice: () => '', keepDevice() {}, forgetDevice: async () => {},
    keptDeviceKey: () => held.kept,
    freshSignInKey: async () => { held.made += 1; return 'ab'.repeat(32) },
    preparedSignInKey: async () => 'ab'.repeat(32), shelvedSignInKey: async () => null,
    keepTheSignInKey: async id => { held.keptAs.push(id); held.kept = { id, shelved: true } },
    signedHello: async (key, nonce) => 'signed:' + key.id + ':' + nonce,
    KEPT_IN_REACH: '', keepsTheSignInKeyOutOfReach: () => true,
    ...overrides,
  })
  const arriving = (hash, answer, overrides) => harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: {
      window: { location: { hash, pathname: '/', search: '', origin: 'https://box.test' }, history: { replaceState() {} }, setTimeout, clearTimeout },
      navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/129.0 Safari/537.36' },
      performance: { getEntriesByType: kind => kind === 'navigation' ? [{ type: hash === '' ? 'reload' : 'navigate' }] : [] },
      fetch: async (url, init) => {
        assert.equal(url, '/api/hello')
        const body = JSON.parse(init.body)
        asked.push(body)
        return { ok: true, status: 200, text: async () => JSON.stringify(answer(body)) }
      },
    },
    imports: { './deviceSecret': secrets(overrides) },
  })
  const launched = arriving('#t=printed', body => body.token === undefined ? { token: 'page-1', launch: 'spare-1', ...(body.sign_in_key ? { device_id: 'dev-1' } : {}) } : { token: 'page-2', launch: 'spare-2' })
  await launched.authorize()
  assert.deepEqual(asked[0], { launch: 'printed', sign_in_key: 'ab'.repeat(32), label: 'Chrome on Linux' }, 'a launch exchange did not send a fresh sign-in key and this browser\'s name: ' + JSON.stringify(asked[0]))
  assert.deepEqual(held.keptAs, ['dev-1'], 'the page did not keep its sign-in key under the device id the daemon answered')
  assert.equal(launched.thisDevice(), '', 'a launch page took the device id as its own while it still signs in by its link')
  await launched.renew(launched.currentToken())
  assert.deepEqual(asked[1], { launch: 'spare-1', token: 'page-1' }, 'a renewal sent a sign-in key, which would enroll a second device: ' + JSON.stringify(asked[1]))
  assert.equal(held.made, 1, 'a renewal made a second sign-in key')
  assert.deepEqual(held.keptAs, ['dev-1'], 'a renewal kept a key again')
  asked.length = 0
  const reloaded = arriving('', body => body.signature === undefined ? { nonce: 'n-1' } : { token: 'device-page', this_device: body.device_id })
  await reloaded.authorize()
  assert.deepEqual(asked, [{ device_id: 'dev-1' }, { device_id: 'dev-1', nonce: 'n-1', signature: 'signed:dev-1:n-1' }], 'a reload did not sign in by the kept key: ' + JSON.stringify(asked))
  assert.equal(reloaded.currentToken(), 'device-page', 'a reloaded page is not signed in')
  assert.equal(reloaded.thisDevice(), 'dev-1', 'a reloaded page does not know it is the device')
  asked.length = 0
  held.made = 0
  held.keptAs.length = 0
  const again = arriving('#t=second', () => ({ token: 'page-3', launch: 'spare-3' }))
  await again.authorize()
  assert.deepEqual(asked[0], { launch: 'second' }, 'a browser that already holds a device key sent another to enroll: ' + JSON.stringify(asked[0]))
  assert.equal(held.made, 0, 'a browser that already holds a device key made a fresh one, which drops the one it holds')
  held.kept = null
  asked.length = 0
  const refused = arriving('#t=third', () => ({ token: 'page-4', launch: 'spare-4' }))
  await refused.authorize()
  assert.ok(asked[0].sign_in_key !== undefined, 'the control failed: a browser without a device key sent none')
  assert.deepEqual(held.keptAs, [], 'a page kept a key the daemon did not enroll')
  assert.equal(refused.currentToken(), 'page-4', 'a launch the daemon did not pair did not sign in')
  asked.length = 0
  const unkept = arriving('#t=fourth', () => ({ token: 'page-5', launch: 'spare-5' }), { freshSignInKey: async () => { throw new Error('no site data') } })
  await unkept.authorize()
  assert.deepEqual(asked[0], { launch: 'fourth' }, 'a browser that cannot make a sign-in key sent something other than its link: ' + JSON.stringify(asked[0]))
  assert.equal(unkept.currentToken(), 'page-5', 'a browser that cannot make a sign-in key did not sign in by its link')
  const lost = arriving('#t=fifth', () => ({ token: 'page-6', launch: 'spare-6', device_id: 'dev-6' }), { keepTheSignInKey: async () => { throw new Error('no site data') } })
  await lost.authorize()
  assert.equal(lost.currentToken(), 'page-6', 'a page that could not keep the key the daemon paired did not sign in by its link')
  held.kept = null
  const madeBefore = held.made
  const pairing = arriving('#t=fifth', () => ({ token: 'page-6', launch: 'spare-6' }), { aPairingIsUnderWay: async () => true })
  await pairing.authorize()
  assert.deepEqual(asked.at(-1), { launch: 'fifth' }, 'a launch exchange enrolled a key while a code pairing was under way in this browser: ' + JSON.stringify(asked.at(-1)))
  assert.equal(held.made, madeBefore, 'a launch exchange replaced the key a code pairing under way had prepared')
  console.log('PASS enrolled: a launch page sends a fresh sign-in key, keeps it under the device id the daemon answers, renews without one, and a reload signs in by the kept key')
}
;(process.argv[2] === 'device' ? device() : process.argv[2] === 'reloaded' ? reloaded() : process.argv[2] === 'enrolled' ? enrolled() : run()).catch(error => { console.error(error); process.exitCode = 1 })
