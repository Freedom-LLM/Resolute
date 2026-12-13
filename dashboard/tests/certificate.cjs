const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')

const FINGERPRINT = 'AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89'

function loaded(file, daemon, more = {}) {
  return harness.load(path.join(harness.src, file), {
    globals: { setTimeout, clearTimeout, Promise, navigator: { userAgent: 'Firefox/140.0 (X11; Linux x86_64)' }, window: { setInterval, clearInterval, location: { reload() {} } } },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, ...more },
  })
}

async function shown(file, daemon, more = {}) {
  const module = loaded(file, daemon, more)
  return textOf(await mount(module.default, {}).settle())
}

async function aPageServedOverHttpsShowsTheFingerprintToCompare() {
  const told = loaded('components/CertificateFingerprint.tsx', { certificateFingerprint: async () => FINGERPRINT })
  const text = await shown('components/CertificateFingerprint.tsx', { certificateFingerprint: async () => FINGERPRINT })
  assert.ok(text.includes(FINGERPRINT), 'the fingerprint the browser shows is not on the page: ' + text)
  const steps = told.VERIFY_STEPS.map(step => step.replaceAll('`', ''))
  for (const step of steps) assert.ok(text.includes(step), 'the page does not show the step: ' + step + ' in ' + text)
  assert.ok(text.includes(told.NOT_PROOF), 'the page does not say what to compare it with: ' + text)
  assert.ok(!text.includes('`'), 'a backtick reached the page: ' + text)
  for (const said of [told.VERIFY_STEPS.join(' '), told.CERTIFICATE_UNREAD]) {
    assert.ok(said.includes('`resolute dashboard`') && said.includes('`resolute doctor`'), 'the page does not name the commands that print the fingerprint on the machine: ' + said)
  }
  assert.ok(/^Browser padlock → Certificate details → SHA-256/.test(told.VERIFY_STEPS[0]) && /on the machine/.test(told.VERIFY_STEPS[1]), 'the page does not send the reader to the certificate the browser itself holds and compare it with the machine\'s, the one comparison a machine relaying in the middle cannot pass: ' + told.VERIFY_STEPS.join(' | '))
  assert.ok(/not proof of identity/i.test(told.NOT_PROOF), 'the page does not say that the number it shows proves nothing by itself: ' + told.NOT_PROOF)
  const plain = await shown('components/CertificateFingerprint.tsx', { certificateFingerprint: async () => null })
  assert.equal(plain, '', 'a page served without a certificate shows a fingerprint section: ' + plain)
  const failed = await shown('components/CertificateFingerprint.tsx', { certificateFingerprint: async () => { throw new Error('The daemon could not be reached.') } })
  assert.ok(failed.includes(told.CERTIFICATE_UNREAD.replaceAll('`', '')) && failed.includes('The daemon could not be reached.'), 'a fingerprint the page could not read is shown as no certificate: ' + failed)
  console.log('PASS fingerprint: a page over HTTPS shows the certificate fingerprint, and one without a certificate shows none')
}

async function thePairingPageCarriesIt() {
  const pairing = await shown('components/PairThisDevice.tsx', {
    DaemonError: class extends Error {}, askToPair: async () => ({ pairing: '', code: '' }), needsToPair: () => true, pairingApproved: async () => false, certificateFingerprint: async () => FINGERPRINT,
  }, {
    '../submitOnce': { useSubmitOnce: () => work => work },
  })
  assert.ok(pairing.includes('pair this device') && pairing.includes(FINGERPRINT), 'the pairing page does not show the fingerprint: ' + pairing)
  assert.ok(pairing.includes('Verify:') && pairing.includes('not proof of identity'), 'the control failed: the pairing page lost its verify steps: ' + pairing)
  console.log('PASS places: the pairing page shows the fingerprint with its verify steps')
}

async function main() {
  await aPageServedOverHttpsShowsTheFingerprintToCompare()
  await thePairingPageCarriesIt()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
