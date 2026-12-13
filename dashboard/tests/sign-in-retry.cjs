const assert = require('node:assert/strict')
const path = require('node:path')
const crypto = require('node:crypto')
const harness = require('./harness.cjs')

const HELD_FULL = 'This daemon is already holding as many pages as it serves. Close a page you no longer use and reload this one.'

function aDaemonIdentity() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519')
  const key = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url').toString('hex')
  const outcome = answer => typeof answer.nonce === 'string' ? 'nonce ' + answer.nonce : typeof answer.token === 'string' && answer.token.length > 0 ? 'token' : answer.paired === false ? 'unpaired' : 'refused'
  return {
    key,
    signs: (answer, challenge, origin) => ({ ...answer, daemon: { key, signature: crypto.sign(null, Buffer.from(['resolute-daemon-hello/1', challenge, origin, outcome(answer)].join('\n')), privateKey).toString('hex') } }),
  }
}

function aPage(answers, signer = null, pinned = null, hash = '', origin = 'http://resolute-box:1776') {
  const kept = new Map([['resolute.device', 'a'.repeat(64)]])
  if (pinned !== null) kept.set('resolute.daemon_identity', pinned)
  const sent = []
  const window = {
    location: { hash, pathname: '/', search: '', origin },
    history: { replaceState() {} },
    localStorage: { getItem: name => (kept.has(name) ? kept.get(name) : null), setItem: (name, value) => kept.set(name, String(value)), removeItem: name => kept.delete(name) },
    crypto: { getRandomValues: bytes => crypto.getRandomValues(bytes) },
    setTimeout, clearTimeout,
  }
  const module = harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: { window, fetch: async (url, init) => {
      assert.equal(url, '/api/hello', 'the page asked for something other than a sign-in: ' + url)
      const body = JSON.parse(init.body)
      sent.push(body)
      const [status, answer] = body.only_prove === true ? [200, { proves: true }] : answers.shift()
      const said = signer === null ? answer : signer.signs(answer, init.headers['X-Resolute-Challenge'] ?? '', window.location.origin)
      return { ok: status === 200, status, text: async () => JSON.stringify(said) }
    }, Uint8Array, TextEncoder, BigInt, DataView, ArrayBuffer },
  })
  return { module, kept, sent }
}

async function aSignInTheDaemonKeptButThePageNeverHeardIsRetriedWithTheSameKey() {
  const page = aPage([[503, { error: HELD_FULL }], [200, { token: 'page-token', this_device: 'dev123456789' }]])
  await assert.rejects(page.module.authorize(), error => error.message === HELD_FULL, 'the refusal was not said in the daemon\'s words')
  assert.equal(page.kept.get('resolute.device'), 'a'.repeat(64), 'a sign-in with no definite answer threw the device\'s secret away')
  const prepared = page.kept.get('resolute.device_key.prepared')
  assert.match(prepared ?? '', /^[0-9a-f]{64}$/, 'a sign-in with no definite answer threw the prepared key away')
  await page.module.authorize()
  assert.equal(page.sent.length, 2)
  assert.match(page.sent[0].sign_in_key, /^[0-9a-f]{64}$/)
  assert.equal(page.sent[1].sign_in_key, page.sent[0].sign_in_key, 'the retry sent a new key, so a daemon that kept the first one refuses the device and it is unpaired for good')
  assert.deepEqual(JSON.parse(page.kept.get('resolute.device_key')), { id: 'dev123456789', seed: prepared }, 'the key kept after sign-in is not the one the daemon enrolled')
  assert.equal(page.kept.has('resolute.device_key.prepared'), false)
  assert.equal(page.kept.has('resolute.device'), false, 'the old secret is still kept after the key took over')
  console.log('PASS a sign-in by secret that got no definite answer is retried with the same prepared key, and that key is kept')
}

async function aDefiniteRefusalStillForgetsTheDevice() {
  const daemon = aDaemonIdentity()
  const page = aPage([[403, { error: 'This device is not paired with this Resolute any more.', paired: false }]], daemon)
  await assert.rejects(page.module.authorize())
  assert.equal(page.kept.size, 0, 'a device the daemon says is not paired kept its secret or keys')
  console.log('PASS a definite not-paired answer, signed by the daemon, still forgets the device')
}

async function aNotPairedAnswerNobodySignedForgetsNothing() {
  const page = aPage([[403, { error: 'This device is not paired with this Resolute any more.', paired: false }]])
  await assert.rejects(page.module.authorize())
  assert.equal(page.kept.get('resolute.device'), 'a'.repeat(64), 'an unsigned not-paired answer, which anything at this address can send, wiped this browser\'s device')
  console.log('PASS an unsigned not-paired answer forgets nothing')
}

async function anAnswerSignedByAnotherDaemonIsRefusedAndForgetsNothing() {
  const ours = aDaemonIdentity()
  const impostor = aDaemonIdentity()
  const page = aPage([[403, { error: 'This device is not paired with this Resolute any more.', paired: false }]], impostor, ours.key)
  await assert.rejects(page.module.authorize(), error => error.message.includes('not signed by the Resolute this page signed in to') && error.again === true, 'an answer signed by another key was not refused as not this machine')
  assert.equal(page.kept.get('resolute.device'), 'a'.repeat(64), 'an answer signed by another key wiped this browser\'s device')
  assert.equal(page.module.passwordToGive(), null, 'an answer signed by another key set up a password prompt')
  const unsigned = aPage([[200, { token: 'by-impostor', password_required: true, password_set: true }]], null, ours.key)
  await assert.rejects(unsigned.module.authorize(), error => error.message.includes('not signed by the Resolute'), 'a pinned page took an unsigned token')
  assert.equal(unsigned.module.passwordToGive(), null, 'a pinned page asked for the password on an unsigned answer')
  const bent = { key: ours.key, signs: (answer, challenge, origin) => { const said = ours.signs(answer, challenge, origin); const flipped = (parseInt(said.daemon.signature[0], 16) ^ 1).toString(16); return { ...said, daemon: { ...said.daemon, signature: flipped + said.daemon.signature.slice(1) } } } }
  const corrupted = aPage([[200, { token: 'bent', password_required: true, password_set: true }]], bent, ours.key)
  await assert.rejects(corrupted.module.authorize(), error => error.message.includes('not signed by the Resolute'), 'a signature with one bit changed was accepted under the pinned key')
  const control = aPage([[200, { token: 'by-ours', password_required: true, password_set: true }]], ours, ours.key)
  await control.module.authorize()
  assert.equal(control.module.passwordToGive(), 'ask', 'the control failed: the pinned daemon\'s own signed answer did not ask for the password')
  console.log('PASS an answer signed by another daemon, or unsigned on a pinned page, gives no prompt and forgets nothing; the pinned daemon still asks')
}

async function aFirstSignedSignInPinsTheDaemonAndARestartNeedsItsSignature() {
  const ours = aDaemonIdentity()
  const page = aPage([[200, { token: 'first' }]], ours)
  await page.module.authorize()
  assert.equal(page.kept.get('resolute.daemon_identity'), ours.key, 'a signed first sign-in did not pin the daemon that signed it')
  const restarted = aPage([[200, { token: 'after-restart', password_required: true, password_set: true }]])
  restarted.module.signInAgainAfterARestart()
  await assert.rejects(restarted.module.authorize(), error => error.message.includes('never had a signed answer') && error.again !== true, 'an unsigned answer after a restart was taken, or the page that never had a signed answer promised to retry')
  assert.equal(restarted.module.passwordToGive(), null, 'an unsigned answer after a restart asked for the password')
  console.log('PASS a first signed sign-in pins the daemon, and after a restart an unsigned answer gets no password prompt')
}

async function aRenewalDuringARestartNeedsTheDaemonsSignature() {
  const page = aPage([[200, { token: 'before', launch: 'spare' }], [200, { token: 'relayed', password_required: true, password_set: true }]])
  await page.module.authorize()
  page.module.aRestartIsUnderWay()
  await assert.rejects(page.module.renew('before'), error => error.message.includes('never had a signed answer') && error.again !== true, 'an unsigned renewal during a restart was taken, or the page that never had a signed answer promised to retry')
  assert.equal(page.module.passwordToGive(), null, 'an unsigned renewal during a restart asked for the password')
  console.log('PASS a renewal during a restart, before any pin, needs the daemon\'s signature')
}

async function anOpenDevicePageRenewsWithOnlyItsOwnPageCapabilities() {
  const page = aPage([[200, { token: 'page-token', this_device: 'dev123456789', launch: 'page-spare' }], [200, { token: 'next-token', launch: 'next-spare' }]])
  await page.module.authorize()
  await page.module.renew('page-token')
  assert.deepEqual(JSON.parse(JSON.stringify(page.sent[1])), { launch: 'page-spare', token: 'page-token' })
  const another = aPage([[200, { token: 'fresh-token' }]])
  await another.module.authorize()
  assert.equal(another.sent[0].token, undefined)
  assert.equal(another.sent[0].launch, undefined)
  console.log('PASS only the open page holds its renewal capabilities; a fresh page signs in afresh')
}

async function aLinkFromTheMachineReplacesAPinOnlyForTheKeyItCarries() {
  const before = aDaemonIdentity()
  const after = aDaemonIdentity()
  const impostor = aDaemonIdentity()
  const link = '#t=' + 'f'.repeat(64) + '&k=' + after.key
  const moved = aPage([[200, { token: 'by-new-key', password_required: true, password_set: true }]], after, before.key, link)
  await moved.module.authorize()
  assert.equal(moved.sent.find(sent => sent.only_prove !== true).launch, 'f'.repeat(64), 'the key in the link was sent as part of the launch token')
  assert.equal(moved.kept.get('resolute.daemon_identity'), after.key, 'a link from the machine carrying its new key did not replace the old pin')
  assert.equal(moved.module.passwordToGive(), 'ask', 'the daemon with the key the link named did not get to ask for the password')
  const relayed = aPage([[200, { token: 'by-impostor', password_required: true, password_set: true }]], impostor, before.key, link)
  await assert.rejects(relayed.module.authorize(), error => error.message.includes('not signed by the Resolute'), 'an answer signed by a key other than the one the link carries was taken')
  assert.equal(relayed.kept.get('resolute.daemon_identity'), before.key, 'a link whose key the answer did not match replaced the pin')
  const bare = aPage([[200, { token: 'by-new-key', password_required: true, password_set: true }]], after, before.key, '#t=' + 'f'.repeat(64))
  await assert.rejects(bare.module.authorize(), error => error.message.includes('not signed by the Resolute'), 'the control failed: a link with no key replaced the pin')
  console.log('PASS a link from the machine replaces the pin only with the key it carries; any other signer, or a link with no key, is refused')
}

async function aPageTheDaemonNeverSignedForSaysToReloadAndPromisesNoRetry() {
  const page = aPage([[200, { token: 'first' }], [200, { token: 'relayed', password_required: true, password_set: true }]], null, null, '#t=' + 'f'.repeat(64), 'http://localhost:1776')
  await page.module.authorize()
  assert.equal(page.kept.has('resolute.daemon_identity'), false, 'the control failed: an unsigned first sign-in pinned a key')
  page.module.signInAgainAfterARestart()
  await assert.rejects(page.module.authorize(), error => {
    assert.equal(error.again === true, false, 'a page that never had a signed answer at its address promised to retry after a restart, which every retry refuses: ' + error.message)
    assert.ok(error.message.includes('Reload this page') && error.message.includes('`resolute dashboard`'), 'the refusal does not say how to get back in: ' + error.message)
    assert.ok(!error.message.includes('tries again by itself'), 'the refusal promises a retry the page cannot make: ' + error.message)
    return true
  })
  assert.equal(page.module.passwordToGive(), null, 'an unsigned answer after a restart asked for the password')
  const ours = aDaemonIdentity()
  const pinned = aPage([[200, { token: 'relayed', password_required: true, password_set: true }]], null, ours.key, '', 'http://localhost:1776')
  pinned.module.signInAgainAfterARestart()
  await assert.rejects(pinned.module.authorize(), error => error.message.includes('not signed by the Resolute this page signed in to') && error.again === true, 'the control failed: a pinned page refused an unsigned answer after a restart without retrying')
  console.log('PASS a link with no key signs in at first use, and after a restart a page never signed for says to reload and promises no retry; a pinned page still retries')
}

async function aPinnedPageProvesTheDaemonBeforeItSendsItsLinkOrToken() {
  const ours = aDaemonIdentity()
  const impostor = aDaemonIdentity()
  let answering = ours
  const switching = { key: ours.key, signs: (answer, challenge, origin) => answering.signs(answer, challenge, origin) }
  const page = aPage([[200, { token: 'first', launch: 'spare-1' }], [200, { token: 'second', launch: 'spare-2' }]], switching, ours.key)
  await page.module.authorize()
  assert.deepEqual(page.sent[0], { only_prove: true }, 'a pinned page sent something before the daemon proved itself: ' + JSON.stringify(page.sent[0]))
  answering = impostor
  page.module.aRestartIsUnderWay()
  const before = page.sent.length
  await assert.rejects(page.module.renew('first'), error => error.message.includes('not signed by the Resolute this page signed in to'), 'a pinned page took an impostor\'s answer to its retry')
  const toTheImpostor = page.sent.slice(before)
  assert.ok(toTheImpostor.length > 0, 'the control failed: the retry sent nothing')
  for (const sent of toTheImpostor) assert.ok(!('launch' in sent) && !('token' in sent) && !('device' in sent), 'a pinned page sent its kept credentials to whatever answered its retry, before that answer proved the daemon: ' + JSON.stringify(sent))
  answering = ours
  const again = page.sent.length
  await page.module.renew('first')
  const toOurs = page.sent.slice(again)
  assert.deepEqual(toOurs[0], { only_prove: true }, 'the control failed: the retry to the real daemon did not prove it first')
  assert.ok(toOurs.some(sent => sent.launch === 'spare-1' && sent.token === 'first'), 'the control failed: the real daemon, once proved, was not sent the page\'s link and token: ' + JSON.stringify(toOurs))
  console.log('PASS a pinned page proves the daemon before it sends its link or token: an impostor on its retry gets neither, the real daemon gets both after its proof')
}

async function main() {
  await anOpenDevicePageRenewsWithOnlyItsOwnPageCapabilities()
  await aSignInTheDaemonKeptButThePageNeverHeardIsRetriedWithTheSameKey()
  await aDefiniteRefusalStillForgetsTheDevice()
  await aNotPairedAnswerNobodySignedForgetsNothing()
  await anAnswerSignedByAnotherDaemonIsRefusedAndForgetsNothing()
  await aFirstSignedSignInPinsTheDaemonAndARestartNeedsItsSignature()
  await aRenewalDuringARestartNeedsTheDaemonsSignature()
  await aLinkFromTheMachineReplacesAPinOnlyForTheKeyItCarries()
  await aPageTheDaemonNeverSignedForSaysToReloadAndPromisesNoRetry()
  await aPinnedPageProvesTheDaemonBeforeItSendsItsLinkOrToken()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
