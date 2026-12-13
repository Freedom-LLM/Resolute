const assert = require('node:assert/strict')
const crypto = require('node:crypto')
const path = require('node:path')
const harness = require('./harness.cjs')

const ORIGIN = 'http://resolute-box:1776'
const OLD_SECRET = 'ab'.repeat(32)

function storage(kept) {
  return {
    getItem: name => (kept.has(name) ? kept.get(name) : null),
    setItem: (name, value) => kept.set(name, String(value)),
    removeItem: name => kept.delete(name),
  }
}

function verifies(publicHex, message, signatureHex) {
  const key = crypto.createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: Buffer.from(publicHex, 'hex').toString('base64url') }, format: 'jwk' })
  return crypto.verify(null, Buffer.from(message), key, Buffer.from(signatureHex, 'hex'))
}

function daemon(sent, keys) {
  return async (url, init) => {
    const body = JSON.parse(init.body)
    sent.push({ url, body })
    const reply = (status, fields) => ({ ok: status === 200, status, text: async () => JSON.stringify(fields) })
    if (url === '/api/pair') {
      keys.set('dev1', body.sign_in_key)
      return reply(200, { pairing: 'p1', code: 'ABCD-EFGH' })
    }
    if (url === '/api/pair/wait') return reply(200, { approved: true, device_id: 'dev1' })
    if (url !== '/api/hello') throw new Error('Unexpected request ' + url)
    if (typeof body.device === 'string') {
      if (body.device !== OLD_SECRET || typeof body.sign_in_key !== 'string') return reply(403, { error: 'not paired', paired: false })
      keys.set('dev2', body.sign_in_key)
      return reply(200, { token: 'by-secret', this_device: 'dev2' })
    }
    if (typeof body.device_id === 'string' && typeof body.signature !== 'string') return reply(200, { nonce: 'n-' + sent.length })
    if (typeof body.device_id === 'string') {
      const signed = ['resolute-device-hello/1', body.nonce, body.device_id, ORIGIN].join('\n')
      const key = keys.get(body.device_id)
      if (key === undefined || !verifies(key, signed, body.signature)) return reply(403, { error: 'not signed', paired: false })
      return reply(200, { token: 'by-key', this_device: body.device_id })
    }
    return reply(403, { error: 'no launch link' })
  }
}

function page(kept, sent, keys) {
  const window = {
    localStorage: storage(kept),
    crypto: crypto.webcrypto,
    location: { hash: '', origin: ORIGIN, pathname: '/', search: '' },
    history: { replaceState() {} },
    setTimeout,
    clearTimeout,
    addEventListener() {},
    removeEventListener() {},
  }
  return harness.load(path.join(harness.src, 'daemon.ts'), { globals: { window, fetch: daemon(sent, keys), setTimeout, clearTimeout } })
}

async function main() {
  const keys = new Map()
  const kept = new Map()
  const sent = []
  const pairing = page(kept, sent, keys)
  await pairing.askToPair('Tablet', 'cd'.repeat(32))
  assert.equal(await pairing.pairingApproved('p1'), true, 'the page did not take an approval that names its device')
  assert.ok(!kept.has('resolute.device'), 'the page keeps a secret to send at every sign-in')
  const signingIn = page(kept, sent, keys)
  await signingIn.authorize()
  assert.equal(signingIn.currentToken(), 'by-key', 'the paired page did not sign in by its key')
  const hellos = sent.filter(request => request.url === '/api/hello')
  assert.ok(hellos.every(request => request.body.device === undefined), 'a sign-in sent a secret: ' + JSON.stringify(hellos))
  assert.ok(hellos.some(request => typeof request.body.signature === 'string'), 'no sign-in carried a signature: ' + JSON.stringify(hellos))

  const before = new Map([['resolute.device', OLD_SECRET]])
  const migrating = page(before, sent, keys)
  await migrating.authorize()
  assert.equal(migrating.currentToken(), 'by-secret', 'the control failed: a device paired before did not sign in by its secret')
  assert.ok(!before.has('resolute.device'), 'a device that enrolled its key still keeps its old secret')
  const after = sent.length
  const migrated = page(before, sent, keys)
  await migrated.authorize()
  assert.equal(migrated.currentToken(), 'by-key', 'a migrated device did not sign in by the key it enrolled')
  assert.ok(sent.slice(after).every(request => request.body.device === undefined), 'a migrated device sent its old secret again')
  console.log('PASS device_hello: a paired page signs in by a signature over a fresh nonce and keeps no secret; a page paired before sends its secret once, with its new key, and then signs by the key')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
