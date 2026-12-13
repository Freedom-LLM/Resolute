const assert = require('node:assert/strict')
const path = require('node:path')
const nodeCrypto = require('node:crypto')
const harness = require('./harness.cjs')

const globals = { setTimeout, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, Math, Array, Number, String, Error, parseInt }
const load = name => harness.load(path.join(harness.src, 'crypto/' + name + '.ts'), { globals, imports: {} })

const hex = load('hex')
const { sha256 } = load('sha256')
const { sha512 } = load('sha512')
const ed = load('ed25519')

const text = value => hex.utf8(value)
const said = []

function vectors() {
  assert.equal(hex.toHex(sha256(text('abc'))), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad', 'SHA-256 of "abc"')
  assert.equal(hex.toHex(sha256(text(''))), 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855', 'SHA-256 of nothing')
  assert.equal(hex.toHex(sha512(text('abc'))), 'ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f', 'SHA-512 of "abc"')
  const tests = [
    ['9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60', 'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a', '', 'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b'],
    ['4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb', '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c', '72', '92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00'],
    ['c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7', 'fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025', 'af82', '6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a'],
  ]
  tests.forEach(([seed, publicKey, message, signature], i) => {
    const key = ed.keyFromSeed(hex.fromHex(seed))
    assert.equal(hex.toHex(key.publicKey), publicKey, 'RFC 8032 TEST ' + (i + 1) + ' public key')
    assert.equal(hex.toHex(ed.sign(key, hex.fromHex(message))), signature, 'RFC 8032 TEST ' + (i + 1) + ' signature')
  })
  said.push('PASS vectors: SHA-256 abc and empty, SHA-512 abc, RFC 8032 TEST 1, 2 and 3 public keys and signatures')
}

function againstNode() {
  for (let round = 0; round < 40; round++) {
    const message = nodeCrypto.randomBytes(round * 7)
    assert.equal(hex.toHex(sha256(message)), nodeCrypto.createHash('sha256').update(message).digest('hex'), 'SHA-256 differs from node at ' + message.length + ' bytes')
    assert.equal(hex.toHex(sha512(message)), nodeCrypto.createHash('sha512').update(message).digest('hex'), 'SHA-512 differs from node at ' + message.length + ' bytes')
    const seed = nodeCrypto.randomBytes(32)
    const key = ed.keyFromSeed(seed)
    const signature = ed.sign(key, message)
    const nodeKey = nodeCrypto.createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), Buffer.from(key.publicKey)]), format: 'der', type: 'spki' })
    assert.ok(nodeCrypto.verify(null, message, nodeKey, signature), 'node does not verify a page-made signature')
    const nodePrivate = nodeCrypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' })
    assert.equal(hex.toHex(signature), nodeCrypto.sign(null, message, nodePrivate).toString('hex'), 'the page and node sign the same message differently')
  }
  said.push('PASS againstNode: 40 random inputs each give node\'s SHA-256, SHA-512 and Ed25519 public key and signature')
}

const cases = { vectors, againstNode }
Promise.resolve()
  .then(() => cases[process.argv[2]]())
  .then(() => {
    for (const line of said) console.log(line)
  })
  .catch(error => {
    console.error(error)
    process.exitCode = 1
  })
