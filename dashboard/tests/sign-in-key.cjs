const assert = require('node:assert/strict')
const path = require('node:path')
const nodeCrypto = require('node:crypto')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')
const { fakeIndexedDB } = require('./indexeddb.cjs')

const ORIGIN = 'https://resolute-box:1776'
const GLOBALS = { setTimeout, clearTimeout, setImmediate, TextEncoder, TextDecoder, Uint8Array, Uint32Array, DataView, ArrayBuffer, BigInt, parseInt, Math, Array, Number, String, Promise, Object, JSON, Map, Error }

function storage(initial = {}) {
  const held = new Map(Object.entries(initial))
  return { held, getItem: key => (held.has(key) ? held.get(key) : null), setItem: (key, value) => held.set(key, String(value)), removeItem: key => held.delete(key) }
}

function withoutEd25519(subtle) {
  return {
    generateKey: (algorithm, ...rest) => (algorithm.name === 'Ed25519' ? Promise.reject(new Error('NotSupportedError')) : subtle.generateKey(algorithm, ...rest)),
    exportKey: (...args) => subtle.exportKey(...args),
    sign: (...args) => subtle.sign(...args),
  }
}

function aPage({ kept = storage(), secure = true, ed25519 = true, indexedDB = fakeIndexedDB(), answers = [] } = {}) {
  const sent = []
  const crypto = secure ? { subtle: ed25519 ? nodeCrypto.webcrypto.subtle : withoutEd25519(nodeCrypto.webcrypto.subtle), getRandomValues: bytes => nodeCrypto.webcrypto.getRandomValues(bytes) } : { getRandomValues: bytes => nodeCrypto.webcrypto.getRandomValues(bytes) }
  const window = {
    location: { hash: '', pathname: '/', search: '', origin: ORIGIN },
    history: { replaceState() {} },
    localStorage: kept,
    indexedDB: secure ? indexedDB : undefined,
    isSecureContext: secure,
    crypto,
    setTimeout, clearTimeout,
  }
  const fetch = async (url, init) => {
    const body = JSON.parse(init.body)
    sent.push({ url, body })
    const [status, answer] = answers.shift()
    return { ok: status === 200, status, text: async () => JSON.stringify(typeof answer === 'function' ? answer(body) : answer) }
  }
  const daemon = harness.load(path.join(harness.src, 'daemon.ts'), { level: 'admin', globals: { window, fetch, ...GLOBALS } })
  return { daemon, kept, sent, indexedDB, window }
}

function verifies(publicKey, signature, nonce, id, movesTo = null) {
  const lines = ['resolute-device-hello/1', nonce, id, ORIGIN]
  const bytes = Buffer.from((movesTo === null ? lines : [...lines, movesTo]).join('\n'), 'utf8')
  if (publicKey.startsWith('p256:')) {
    const key = nodeCrypto.createPublicKey({ key: { kty: 'EC', crv: 'P-256', x: Buffer.from(publicKey.slice(7, 71), 'hex').toString('base64url'), y: Buffer.from(publicKey.slice(71), 'hex').toString('base64url') }, format: 'jwk' })
    return nodeCrypto.verify('sha256', bytes, { key, dsaEncoding: 'ieee-p1363' }, Buffer.from(signature, 'hex'))
  }
  const key = nodeCrypto.createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), Buffer.from(publicKey, 'hex')]), format: 'der', type: 'spki' })
  return nodeCrypto.verify(null, bytes, key, Buffer.from(signature, 'hex'))
}

const looksLikeAKeyOrASecret = value => /[0-9a-f]{64}/i.test(value)

async function pairAndSignIn(options) {
  const page = aPage({ ...options, answers: [
    [200, { pairing: 'p1', code: 'ABCD-EFGH' }],
    [200, { approved: true, device_id: 'dev123456789' }],
    [200, { nonce: 'ab'.repeat(32), expires_in: 60 }],
    [200, { token: 'page-token', this_device: 'dev123456789' }],
  ] })
  await page.daemon.askToPair('Tablet', 'cd'.repeat(32))
  assert.equal(await page.daemon.pairingApproved('p1'), true)
  const enrolled = page.sent[0].body.sign_in_key
  await page.daemon.authorize()
  const signed = page.sent[3].body
  return { page, enrolled, signed }
}

async function aPairedPageKeepsNoKeyOrSecretAPageScriptCanRead() {
  const { page, enrolled, signed } = await pairAndSignIn({})
  assert.match(enrolled, /^[0-9a-f]{64}$/, 'the Ed25519 sign-in key sent at pairing is not 32 bytes of hex')
  const stored = [...page.kept.held.entries()]
  assert.ok(!stored.some(([, value]) => looksLikeAKeyOrASecret(value)), 'after pairing, site storage holds a value that reads as a seed or a secret: ' + JSON.stringify(stored))
  const held = page.indexedDB.shelves.get('keys').get('sign-in')
  assert.ok(held && held.key instanceof globalThis.CryptoKey, 'the sign-in key is not a CryptoKey in the browser\'s key store')
  assert.equal(held.key.extractable, false, 'the sign-in key can be exported by a page script')
  await assert.rejects(nodeCrypto.webcrypto.subtle.exportKey('pkcs8', held.key))
  assert.equal(signed.device_id, 'dev123456789')
  assert.ok(verifies(enrolled, signed.signature, signed.nonce, 'dev123456789'), 'the signed sign-in does not verify under the key sent at pairing')
  assert.equal(signed.sign_in_key, undefined, 'a page that already holds its key out of reach asked to move to another')
  console.log('PASS paired: no seed or secret in site storage, a non-extractable Ed25519 CryptoKey in IndexedDB, and the sign-in verifies under the enrolled key')
}

async function aBrowserWithoutEd25519UsesP256() {
  const { page, enrolled, signed } = await pairAndSignIn({ ed25519: false })
  assert.match(enrolled, /^p256:04[0-9a-f]{128}$/, 'a browser without Ed25519 did not send a P-256 key: ' + enrolled)
  assert.ok(![...page.kept.held.values()].some(looksLikeAKeyOrASecret), 'site storage holds a seed or a secret')
  assert.ok(verifies(enrolled, signed.signature, signed.nonce, 'dev123456789'), 'the P-256 sign-in does not verify under the key sent at pairing')
  console.log('PASS fallback: a browser without Ed25519 pairs with a non-extractable P-256 key and signs with it')
}

async function aSeedPairedBeforeMovesToAKeyOutOfReachAtItsNextSignIn() {
  const seed = '5e'.repeat(32)
  const kept = storage({ 'resolute.device_key': JSON.stringify({ id: 'dev123456789', seed }) })
  const indexedDB = fakeIndexedDB()
  const lost = aPage({ kept, indexedDB, answers: [[200, { nonce: '01'.repeat(32), expires_in: 60 }], [503, { error: 'held for now' }]] })
  await assert.rejects(lost.daemon.authorize())
  const moving = lost.sent[1].body.sign_in_key
  assert.match(moving, /^[0-9a-f]{64}$/, 'a seed-held device did not offer a key out of reach at its next sign-in')
  const seedKey = nodeCrypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), Buffer.from(seed, 'hex')]), format: 'der', type: 'pkcs8' })
  const seedPublic = nodeCrypto.createPublicKey(seedKey).export({ format: 'der', type: 'spki' }).subarray(12).toString('hex')
  assert.ok(verifies(seedPublic, lost.sent[1].body.signature, lost.sent[1].body.nonce, 'dev123456789', moving), 'the move, its new key included, was not signed with the key the daemon knows')
  assert.ok(!verifies(seedPublic, lost.sent[1].body.signature, lost.sent[1].body.nonce, 'dev123456789'), 'the new key a move names is outside the signature, so whoever alters the request in flight can name their own')
  assert.equal(JSON.parse(kept.held.get('resolute.device_key')).seed, seed, 'an answer that never came threw the seed away')
  const page = aPage({ kept, indexedDB, answers: [[200, { nonce: '02'.repeat(32), expires_in: 60 }], [200, { token: 'page-token', this_device: 'dev123456789' }]] })
  await page.daemon.authorize()
  assert.equal(page.sent[1].body.sign_in_key, moving, 'the retry offered a different key, so a daemon that took the first refuses the device')
  assert.ok(![...kept.held.values()].some(looksLikeAKeyOrASecret), 'the seed is still in site storage after the daemon took the new key')
  assert.equal(indexedDB.shelves.get('keys').get('sign-in').key.extractable, false)
  console.log('PASS migrate: a seed-held device offers a non-extractable key signed by its seed, keeps the seed through a lost answer, offers the same key again, and drops the seed once taken')
}

async function aMoveCutOffBeforeItsMarkerResumesTheSameKey() {
  const seed = '6f'.repeat(32)
  const seedEntry = JSON.stringify({ id: 'dev123456789', seed })
  const kept = storage({ 'resolute.device_key': seedEntry })
  const indexedDB = fakeIndexedDB()
  const first = aPage({ kept, indexedDB, answers: [[200, { nonce: '03'.repeat(32), expires_in: 60 }], [200, { token: 'page-token', this_device: 'dev123456789' }]] })
  await first.daemon.authorize()
  const moving = first.sent[1].body.sign_in_key
  kept.held.delete('resolute.device_key.held')
  kept.held.set('resolute.device_key', seedEntry)
  assert.ok(indexedDB.shelves.get('keys').get('sign-in'), 'the control failed: the shelf move did not happen')
  const next = aPage({ kept, indexedDB, answers: [[200, { nonce: '04'.repeat(32), expires_in: 60 }], [200, { token: 'page-token', this_device: 'dev123456789' }]] })
  await next.daemon.authorize()
  assert.equal(next.sent[1].body.sign_in_key, moving, 'a page closed after the shelf move and before its marker offered a different key next time, which the daemon refuses, so the device is unpaired')
  assert.equal(kept.held.get('resolute.device_key.held'), 'dev123456789', 'the resumed move did not finish: no marker')
  assert.ok(![...kept.held.values()].some(looksLikeAKeyOrASecret), 'the seed is still in site storage after the resumed move')
  console.log('PASS cut off: a move stopped between the shelf and its marker resumes with the same key and finishes')
}

async function aBrowserWithoutTheApiKeepsTheSeedFallbackAndSaysSo() {
  const { page, enrolled, signed } = await pairAndSignIn({ secure: false })
  assert.match(enrolled, /^[0-9a-f]{64}$/)
  assert.ok(verifies(enrolled, signed.signature, signed.nonce, 'dev123456789'), 'a browser without the API cannot sign in')
  assert.ok(JSON.parse(page.kept.held.get('resolute.device_key')).seed, 'the control failed: a browser without the API did not keep the fallback seed')
  const secret = harness.load(path.join(harness.src, 'deviceSecret.ts'), { globals: { window: page.window, ...GLOBALS } })
  const panel = harness.load(path.join(harness.src, 'components/SettingsDevices.tsx'), {
    level: 'admin',
    globals: { window: { ...page.window, setInterval: () => 0, clearInterval() {} }, ...GLOBALS },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { thisDevice: () => 'dev123456789', KEPT_IN_REACH: secret.KEPT_IN_REACH, keepsTheSignInKeyOutOfReach: secret.keepsTheSignInKeyOutOfReach, devices: async () => ({ paired: [{ id: 'dev123456789', label: 'This laptop', paired_at: 1, last_seen: 2 }], waiting: [] }) },
      '../reachable': { useTimesReached: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const tree = await mount(panel.default, {}).settle()
  assert.ok(textOf(tree).includes(secret.KEPT_IN_REACH), 'a browser that cannot keep the key out of reach is not told so on the page')
  console.log('PASS without the API: the seed fallback still pairs and signs in, and its row under Settings, Devices says where the key is kept')
}

async function main() {
  await aPairedPageKeepsNoKeyOrSecretAPageScriptCanRead()
  await aBrowserWithoutEd25519UsesP256()
  await aSeedPairedBeforeMovesToAKeyOutOfReachAtItsNextSignIn()
  await aMoveCutOffBeforeItsMarkerResumesTheSameKey()
  await aBrowserWithoutTheApiKeepsTheSeedFallbackAndSaysSo()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
