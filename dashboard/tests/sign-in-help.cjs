const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const ORIGIN = 'https://10.0.0.10:1776'

function help() {
  return harness.load(path.join(harness.src, 'components/SignInHelp.tsx'), { imports: { react, 'react/jsx-runtime': jsx } })
}

async function shown(standing) {
  const module = help()
  return mount(module.default, { standing, origin: ORIGIN }).settle()
}

async function eachStandingLeadsWithTheWayIn() {
  const told = help()
  const none = await shown('no-link')
  const text = textOf(none)
  assert.ok(text.startsWith('⚠ ' + told.HEADS['no-link'][0]), 'the signed-out page does not lead with what is wrong: ' + text.slice(0, 120))
  for (const step of told.OPEN_STEPS) assert.ok(text.includes(step), 'a step to open the dashboard is missing: ' + step)
  const commands = nodes(none).filter(node => node.type === 'code').map(node => textOf(node))
  assert.deepEqual(commands.slice(0, 2), ['resolute dashboard', ORIGIN + '/#t=…'], 'the steps do not name the command and this machine\'s address: ' + JSON.stringify(commands))
  for (const rule of told.LINK_RULES) assert.ok(text.includes(rule.replaceAll('`', '')), 'a link rule is missing: ' + rule)
  assert.ok(!text.includes('`'), 'a backtick reached the page: ' + text)
  const spent = textOf(await shown('spent-link'))
  assert.ok(spent.startsWith('⚠ ' + told.HEADS['spent-link'][0]) && spent.includes(told.HEADS['spent-link'][1]), 'a spent link is told it has no link: ' + spent.slice(0, 120))
  assert.equal(textOf(await shown('other')), '', 'a page refused for another reason is shown the launch-link steps')
  console.log('PASS signedout: a page with no link, or a spent one, leads with the command to run on the machine and the link rules')
}

async function theRulesSayTheDaemonsLifetime() {
  const minutes = Number(process.env.RESOLUTE_LINK_MINUTES)
  assert.ok(Number.isInteger(minutes) && minutes > 0, 'the runner did not pass the daemon\'s link lifetime: ' + process.env.RESOLUTE_LINK_MINUTES)
  const told = help()
  assert.equal(told.LINK_MINUTES, minutes, 'the page says a link lasts ' + told.LINK_MINUTES + ' minutes and the daemon keeps it ' + minutes)
  assert.ok(told.LINK_RULES[0].includes(`${minutes} minutes`), 'the expiry rule does not say the lifetime: ' + told.LINK_RULES[0])
  console.log('PASS lifetime: the expiry the page states is the daemon\'s launch link lifetime')
}

function arriving({ hash = '', navigation = 'navigate', device = '' } = {}) {
  return harness.load(path.join(harness.src, 'daemon.ts'), {
    level: 'admin',
    globals: {
      window: { location: { hash, pathname: '/', search: '' }, history: { replaceState() {} }, setTimeout, clearTimeout },
      performance: { getEntriesByType: kind => kind === 'navigation' ? [{ type: navigation }] : [] },
      fetch: async () => ({ ok: false, status: 403, text: async () => JSON.stringify({ error: 'refused' }) }),
    },
    imports: { './deviceSecret': { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => device, keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: () => '', preparedSignInKey: async () => '', shelvedSignInKey: async () => '', signedHello: async () => '', keepTheSignInKey: async () => {}, KEPT_IN_REACH: '', keepsTheSignInKeyOutOfReach: () => false } },
  })
}

async function theStandingFollowsHowThePageArrived() {
  const standing = async options => {
    const daemon = arriving(options)
    await daemon.authorize().catch(() => {})
    return daemon.signInStanding()
  }
  assert.equal(await standing({}), 'no-link', 'the control failed: a bare address is not read as arriving without a link')
  assert.equal(await standing({ hash: '#t=spent' }), 'spent-link', 'a refused link is read as no link at all')
  assert.equal(await standing({ navigation: 'reload' }), 'spent-link', 'a reload that dropped a link page\'s sign-in is read as never having had a link')
  assert.equal(await standing({ device: 'kept' }), 'other', 'a paired device refused is shown the launch-link steps')
  console.log('PASS standing: the signed-out screen is chosen by how the page arrived')
}

async function anIncompleteFormSaysWhatIsMissing() {
  const pair = harness.load(path.join(harness.src, 'components/PairThisDevice.tsx'), {
    globals: { setTimeout, clearTimeout, Promise, navigator: { userAgent: 'Chrome/140.0 (Windows NT 10.0)' }, window: { setInterval, clearInterval, location: { reload() {} } } },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { DaemonError: class extends Error {}, askToPair: async () => ({ pairing: '', code: '' }), needsToPair: () => true, pairingApproved: async () => false, certificateFingerprint: async () => null },
      '../submitOnce': { useSubmitOnce: () => work => work },
    },
  })
  const shown = mount(pair.default, {})
  nodes(await shown.settle()).find(node => node.type === 'input' && node.props.id === 'pair-name').props.onChange({ target: { value: '  ' } })
  const tree = await shown.settle()
  const asking = nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Request code')
  assert.equal(asking?.props.disabled, true, 'the control failed: an empty form can ask for a code')
  assert.ok(textOf(tree).includes(pair.FILL_IN_TO_ASK), 'a grayed-out button does not say what is missing: ' + textOf(tree))
  console.log('PASS incomplete: a grayed-out Request code says what is missing')
}

async function main() {
  await eachStandingLeadsWithTheWayIn()
  await theRulesSayTheDaemonsLifetime()
  await theStandingFollowsHowThePageArrived()
  await anIncompleteFormSaysWhatIsMissing()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
