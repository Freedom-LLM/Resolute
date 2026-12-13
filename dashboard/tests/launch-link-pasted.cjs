const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

const SECRET = 'Ab3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1eF3hJ5kM7nP9r'

async function presented(hash) {
  const asked = []
  const window = { location: { hash, pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout }
  const module = harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: { window, fetch: async (url, init) => {
      if (url === '/api/hello') {
        asked.push(JSON.parse(init.body).launch)
        return { ok: true, status: 200, text: async () => JSON.stringify({ token: 'token', launch: 'spare' }) }
      }
      throw new Error('Unexpected request ' + url)
    } },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => '', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: () => '', shelvedSignInKey: async () => null, keepTheSignInKey() {}, signedHello: () => '' } },
  })
  await module.authorize()
  return asked
}

async function main() {
  const whole = await presented('#t=' + SECRET)
  assert.deepEqual(whole, [SECRET], 'an unbroken link did not present its secret: ' + JSON.stringify(whole))
  const cut = SECRET.slice(0, 20)
  const rest = SECRET.slice(20)
  for (const hash of ['#t=' + cut + '%20%20%20%20' + rest, '#t=' + cut + '    ' + rest, '#t=' + cut + '\n' + rest, '#t=' + cut + '%0A%20' + rest]) {
    const asked = await presented(hash)
    assert.deepEqual(asked, [SECRET], 'a link broken by a terminal presented ' + JSON.stringify(asked) + ' for ' + JSON.stringify(hash))
  }
  const broken = await presented('#t=' + cut + '%E0%A4%A' + rest)
  assert.equal(broken.length, 1, 'a fragment that does not decode presented nothing')
  console.log('PASS pasted: a launch link broken by spaces or a line break presents the whole secret')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
