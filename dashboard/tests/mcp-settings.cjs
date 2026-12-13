const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const fs = require('node:fs')
const ANSWERS_FILE = process.env.MCP_NETWORK_ANSWERS
if (!ANSWERS_FILE) throw new Error('MCP_NETWORK_ANSWERS names no file. This harness answers from what a real daemon said; run it through cargo test --test the_mcp_settings_page_drives_the_network_door_gate, which writes that file.')
const ANSWERS = JSON.parse(fs.readFileSync(ANSWERS_FILE, 'utf8'))
const LISTED = ANSWERS.list
const WARNING = ANSWERS.plain_warning.warning
const NONCE = ANSWERS.plain_warning.nonce
const [TOKEN_A, TOKEN_B] = LISTED.reservations
const WAITING = LISTED.pending_addresses[0]
const BLOCKED = LISTED.blocked[0].source
const PAIRED = LISTED.devices.find(row => row.security_layer === 2).token_id
const UNPAIRED = LISTED.devices.find(row => row.security_layer === 1 && row.token_id !== WAITING.token_id).token_id
const SAYS_ENABLE = ANSWERS.enable.said
const SLOTS_REFUSAL = `32 MCP places cannot hold the reserved tokens: ${LISTED.reservations.join(', ')}. The manual explains MCP network access under "MCP network access and client places".`

function daemonState() {
  return {
    ...JSON.parse(JSON.stringify(LISTED)),
    savedSlots: LISTED.slots + 8,
    nonce: null,
    slotsTheReservationsNeed: LISTED.slots + 8,
  }
}

function mcpPage({ level = 'admin', refuse = {} } = {}) {
  const sent = []
  const held = daemonState()
  const listed = () => {
    const out = JSON.parse(JSON.stringify(held))
    delete out.savedSlots; delete out.nonce; delete out.slotsTheReservationsNeed
    out.available_network = held.slots - held.reservations.length
    out.network_held_reason = held.network_enabled ? 'Restart the MCP server to apply the saved network settings.' : null
    return out
  }
  const answer = request => {
    if (request.type === 'settings') return { settings: [{ key: 'mcp_server.slots', value: held.savedSlots }] }
    if (request.type === 'setting.set') {
      assert.equal(request.key, 'mcp_server.slots')
      assert.equal(typeof request.value, 'string', 'the daemon reads a setting value only as text')
      if (Number(request.value) < held.slotsTheReservationsNeed) throw new Error(SLOTS_REFUSAL)
      held.savedSlots = Number(request.value)
      return { ...ANSWERS.slots, value: held.savedSlots }
    }
    assert.equal(request.type, 'mcp.network', 'the MCP page sent something other than mcp.network')
    if (refuse[request.action]) throw new Error(refuse[request.action])
    switch (request.action) {
      case 'list': return listed()
      case 'enable': held.network_enabled = true; return ANSWERS.enable
      case 'disable': held.network_enabled = false; held.network_running = false; return ANSWERS.disable
      case 'plain_warning': held.nonce = NONCE; return ANSWERS.plain_warning
      case 'plain_confirm':
        if (request.value !== held.nonce) throw new Error('The MCP plain-connection warning was not confirmed, expired or was already used.')
        held.nonce = null; held.plain_enabled = true; return ANSWERS.plain_confirm
      case 'plain_disable': held.plain_enabled = false; return ANSWERS.plain_disable
      case 'release': held.reservations = held.reservations.filter(id => id !== request.value); return listed()
      case 'unblock': held.blocked = held.blocked.filter(row => row.source !== request.value); return listed()
      case 'approve': {
        const [id, address] = request.value.split(' ')
        held.pending_addresses = held.pending_addresses.filter(row => !(row.token_id === id && row.address === address))
        return listed()
      }
      case 'revoke':
        held.devices = held.devices.filter(row => row.token_id !== request.value)
        held.reservations = held.reservations.filter(id => id !== request.value)
        held.pending_addresses = held.pending_addresses.filter(row => row.token_id !== request.value)
        return listed()
      case 'add_interface': held.trusted_interfaces = [...held.trusted_interfaces.filter(v => v !== request.value), request.value]; return { ...ANSWERS.add_interface, value: held.trusted_interfaces }
      case 'remove_interface': held.trusted_interfaces = held.trusted_interfaces.filter(v => v !== request.value); return { ...ANSWERS.add_interface, value: held.trusted_interfaces }
      case 'add_range': held.trusted_ranges = [...held.trusted_ranges.filter(v => v !== request.value), request.value]; return { ...ANSWERS.add_interface, key: 'mcp_server.trusted_ranges', value: held.trusted_ranges }
      case 'remove_range': held.trusted_ranges = held.trusted_ranges.filter(v => v !== request.value); return { ...ANSWERS.add_interface, key: 'mcp_server.trusted_ranges', value: held.trusted_ranges }
      default: throw new Error('Unknown MCP network action.')
    }
  }
  const module = harness.load(path.join(harness.src, 'components/SettingsMcp.tsx'), {
    level,
    globals: { window: {}, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async request => { sent.push(request); console.log('SENT ' + JSON.stringify(request)); return answer(request) } },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const mounted = mount(module.default, {})
  return { sent, held, settle: mounted.settle }
}

function control(tree, label) {
  const found = nodes(tree).filter(node => node.props?.['aria-label'] === label || (node.type === 'button' && textOf(node).trim() === label))
  assert.equal(found.length, 1, `${found.length} controls are named "${label}"`)
  return found[0]
}
const press = async (page, tree, label) => {
  const held = control(tree, label)
  assert.notEqual(held.props.disabled, true, `"${label}" is disabled`)
  held.props.onClick()
  return page.settle()
}
const actions = page => page.sent.filter(request => request.type === 'mcp.network' && request.action !== 'list').map(request => request.action)
const alertOf = tree => nodes(tree).find(node => node.props?.role === 'alert')
const statusOf = tree => nodes(tree).filter(node => node.props?.role === 'status').map(textOf).join(' ')

async function networkSwitchIsOffAndTurnsOn() {
  const page = mcpPage()
  let tree = await page.settle()
  assert.equal(control(tree, 'Network access').props['aria-checked'], false, 'network access is not shown off when the daemon says it is off')
  tree = await press(page, tree, 'Network access')
  assert.deepEqual(actions(page), ['enable'])
  assert.equal(control(tree, 'Network access').props['aria-checked'], true, 'the switch did not follow the daemon after enable')
  assert.match(textOf(tree), /Restart the MCP server to apply/, 'the held reason the daemon gives is not shown')
  assert.ok(statusOf(tree).includes(SAYS_ENABLE), 'what the daemon said about enable is not shown as it said it')
  assert.ok(textOf(tree).includes('Turning this off stops the MCP server now'), 'the switch does not say, before it is pressed, that turning it off stops the MCP server')
  tree = await press(page, tree, 'Network access')
  assert.deepEqual(actions(page), ['enable', 'disable'])
  assert.ok(statusOf(tree).includes(ANSWERS.disable.said), 'turning network access off does not show what the daemon said happened: ' + statusOf(tree))
  assert.doesNotMatch(textOf(tree), /applies when the daemon restarts/, 'turning network access off stops the MCP server now and the page says it waits for a restart')
  console.log('PASS network access is shown off by default, turns on with enable and off with disable, and shows the daemon held reason')
}

async function plainAsksBeforeItIsSent() {
  const page = mcpPage()
  let tree = await page.settle()
  tree = await press(page, tree, 'Plain connections')
  assert.deepEqual(actions(page), ['plain_warning'], 'turning plain on sent more than the warning request before the owner answered')
  assert.ok(textOf(tree).includes(WARNING), 'the daemon warning text is not shown before plain is confirmed')
  assert.equal(control(tree, 'Plain connections').props['aria-checked'], false, 'plain is shown on before it was confirmed')
  tree = await press(page, tree, 'Cancel')
  assert.deepEqual(actions(page), ['plain_warning'], 'Cancel sent a confirmation')
  assert.ok(!textOf(tree).includes(WARNING), 'Cancel left the warning up')
  tree = await press(page, tree, 'Plain connections')
  tree = await press(page, tree, 'Proceed')
  const confirm = page.sent.find(request => request.action === 'plain_confirm')
  assert.ok(confirm, 'Proceed did not confirm')
  assert.equal(confirm.value, NONCE, 'the confirmation did not carry the warning nonce')
  assert.equal(control(tree, 'Plain connections').props['aria-checked'], true)
  assert.ok(statusOf(tree).includes(ANSWERS.plain_confirm.said), 'what the daemon said about plain confirmation is not shown as it said it')
  assert.equal(textOf(tree).split('Turning this off stops the MCP server now').length - 1, 1, 'the plain switch does not say, before it is pressed, that turning it off stops the MCP server')
  tree = await press(page, tree, 'Plain connections')
  assert.equal(actions(page).at(-1), 'plain_disable', 'turning plain off did not withdraw it')
  assert.ok(statusOf(tree).includes(ANSWERS.plain_disable.said), 'turning plain off does not show what the daemon said happened: ' + statusOf(tree))
  assert.doesNotMatch(textOf(tree), /applies when the daemon restarts/, 'turning plain off stops the MCP server now and the page says it waits for a restart')
  console.log('PASS plain shows the daemon warning and sends plain_confirm with its nonce only after Proceed; Cancel sends nothing; off sends plain_disable')
}

async function slotsRefusalNamesTheTokens() {
  const page = mcpPage()
  let tree = await page.settle()
  const select = control(tree, 'Network places')
  const offered = nodes(select).filter(node => node.type === 'option').map(node => node.props.value)
  console.log('OFFERED ' + offered.join(','))
  assert.deepEqual(offered, ['32', '40', '48', '56', '64'], 'the slot choices are not 32 to 64 in steps of 8')
  assert.equal(select.props.value, String(LISTED.slots + 8))
  select.props.onChange({ target: { value: '32' } })
  tree = await page.settle()
  const sent = page.sent.find(request => request.type === 'setting.set')
  assert.ok(sent, 'choosing places did not write mcp_server.slots')
  assert.equal(sent.value, '32', 'places were not sent as the text the daemon reads')
  const alert = alertOf(tree)
  assert.ok(alert && textOf(alert) === SLOTS_REFUSAL, 'the daemon refusal naming the reserving tokens is not shown as the daemon says it')
  assert.equal(control(tree, 'Network places').props.value, String(LISTED.slots + 8), 'a refused slot count is shown as chosen')
  control(tree, 'Network places').props.onChange({ target: { value: '48' } })
  tree = await page.settle()
  assert.equal(control(tree, 'Network places').props.value, '48')
  assert.ok(statusOf(tree).includes(ANSWERS.slots.said), 'the places count does not show what the daemon said about when it applies: ' + statusOf(tree))
  assert.doesNotMatch(textOf(tree), /applies when the daemon restarts/, 'the page says the places count waits for a daemon restart in its own words')
  assert.equal(alertOf(tree), undefined, 'an accepted change kept the earlier refusal up')
  console.log('PASS places offer 32 to 64, a count below the reservations shows the daemon refusal naming the tokens, an accepted one shows what the daemon said about when it applies')
}

async function releaseUnblockApproveRevoke() {
  const page = mcpPage()
  let tree = await page.settle()
  tree = await press(page, tree, `Release ${TOKEN_A}`)
  assert.ok(page.sent.some(request => request.action === 'release' && request.value === TOKEN_A), 'Release did not send the token ID')
  assert.throws(() => control(tree, `Release ${TOKEN_A}`), /0 controls/, 'a released place is still listed')
  tree = await press(page, tree, `Unblock ${BLOCKED}`)
  assert.ok(page.sent.some(request => request.action === 'unblock' && request.value === BLOCKED))
  assert.match(textOf(tree), /No address is blocked/)
  tree = await press(page, tree, `Approve ${WAITING.token_id} at ${WAITING.address}`)
  assert.ok(page.sent.some(request => request.action === 'approve' && request.value === `${WAITING.token_id} ${WAITING.address}`), 'approve did not send the token ID, a space and the exact address')
  assert.match(textOf(tree), /No token is waiting for a new address/)
  assert.ok(textOf(tree).includes(PAIRED) && /layer 2 \(device key\)/.test(textOf(tree)), 'the device layer is not shown')
  tree = await press(page, tree, `Revoke device ${UNPAIRED}`)
  assert.ok(page.sent.some(request => request.action === 'revoke' && request.value === UNPAIRED))
  assert.throws(() => control(tree, `Revoke device ${UNPAIRED}`), /0 controls/, 'a revoked device is still listed')
  console.log('PASS release, unblock, approve with token and address, and revoke each send their action and the list follows the daemon')
}

async function trustedNetworksAddAndRemove() {
  const page = mcpPage()
  let tree = await page.settle()
  assert.equal(control(tree, 'Add interface').props.disabled, true, 'an empty name can be added')
  const field = nodes(tree).find(node => node.type === 'input')
  field.props.onChange({ target: { value: ' tailscale0 ' } })
  tree = await page.settle()
  tree = await press(page, tree, 'Add interface')
  assert.ok(page.sent.some(request => request.action === 'add_interface' && request.value === 'tailscale0'))
  assert.match(textOf(tree), /tailscale0/)
  assert.ok(statusOf(tree).includes(ANSWERS.add_interface.said), 'what the daemon said about the trusted network change is not shown as it said it')
  nodes(tree).find(node => node.type === 'input').props.onChange({ target: { value: '10.8.0.0/24' } })
  tree = await page.settle()
  tree = await press(page, tree, 'Add range')
  assert.ok(page.sent.some(request => request.action === 'add_range' && request.value === '10.8.0.0/24'))
  tree = await press(page, tree, `Remove interface ${LISTED.trusted_interfaces[0]}`)
  tree = await press(page, tree, `Remove range ${LISTED.trusted_ranges[0]}`)
  assert.deepEqual(actions(page), ['add_interface', 'add_range', 'remove_interface', 'remove_range'])
  assert.ok(!textOf(tree).includes(LISTED.trusted_interfaces[0]) && !textOf(tree).includes(LISTED.trusted_ranges[0]), 'removed trusted networks are still listed')
  console.log('PASS trusted networks list interfaces and ranges, add each kind trimmed, and remove each')
}

async function everyRefusalIsShownAsTheDaemonSaysIt() {
  const refusals = {
    enable: 'Add sse or websocket to mcp_server.transports before enabling network access.',
    release: 'This MCP token holds no reserved place.',
    unblock: 'This MCP source is not blocked.',
    approve: 'Public internet source addresses are always refused for MCP.',
    revoke: 'This MCP token is not issued.',
    add_range: 'A trusted range must be a private CIDR.',
    plain_warning: 'The MCP plain-connection warning cannot be confirmed: no randomness.',
  }
  const page = mcpPage({ refuse: refusals })
  let tree = await page.settle()
  const pressing = { enable: 'Network access', release: `Release ${TOKEN_A}`, unblock: `Unblock ${BLOCKED}`, approve: `Approve ${WAITING.token_id} at ${WAITING.address}`, revoke: `Revoke ${WAITING.token_id}`, plain_warning: 'Plain connections' }
  for (const [action, label] of Object.entries(pressing)) {
    tree = await press(page, tree, label)
    const alert = alertOf(tree)
    assert.ok(alert && textOf(alert) === refusals[action], `the ${action} refusal is not shown as the daemon says it`)
  }
  nodes(tree).find(node => node.type === 'input').props.onChange({ target: { value: '8.8.8.0/24' } })
  tree = await page.settle()
  tree = await press(page, tree, 'Add range')
  assert.equal(textOf(alertOf(tree)), refusals.add_range)
  assert.ok(!textOf(tree).includes(WARNING), 'a refused warning request still asked to proceed')
  console.log('PASS every daemon refusal on the MCP page is shown as an alert in the daemon\'s words')
}

async function belowAdminNothingIsAsked() {
  for (const level of ['read', 'write']) {
    const page = mcpPage({ level })
    const tree = await page.settle()
    assert.deepEqual(page.sent, [], `the page at ${level} asked the daemon for an Admin-only list`)
    assert.match(textOf(tree), /Requires Admin/, `the page at ${level} does not say the MCP section needs Admin`)
  }
  console.log('PASS below Admin the MCP section reads nothing and says it needs Admin')
}

async function noToolLimitIsOffered() {
  const page = mcpPage()
  const tree = await page.settle()
  const read = page.sent.filter(request => request.type === 'settings').flatMap(request => request.keys)
  assert.deepEqual(read, ['mcp_server.slots'], 'the MCP page reads a setting other than its places, so it still shows something no longer set: ' + read.join(', '))
  const labels = nodes(tree).map(node => node.props?.['aria-label']).filter(label => typeof label === 'string')
  assert.ok(!labels.some(label => /tool/i.test(label)), 'the MCP page still offers a tool control: ' + labels.join(', '))
  assert.doesNotMatch(textOf(tree), /tools? per server|tool limit|more tools than|left out/i, 'the MCP page still says a server\'s tools are limited: ' + textOf(tree))
  console.log('PASS the MCP page offers no tool limit and says nothing of one')
}

async function main() {
  await networkSwitchIsOffAndTurnsOn()
  await plainAsksBeforeItIsSent()
  await slotsRefusalNamesTheTokens()
  await releaseUnblockApproveRevoke()
  await trustedNetworksAddAndRemove()
  await everyRefusalIsShownAsTheDaemonSaysIt()
  await belowAdminNothingIsAsked()
  await noToolLimitIsOffered()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
