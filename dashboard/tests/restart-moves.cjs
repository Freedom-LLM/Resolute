const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

function fieldsLoaded() {
  return harness.load(path.join(harness.src, 'components/SettingsFields.ts'), {
    globals: { URL, JSON, Array, Object, Number, Set },
    imports: { '../daemon': { reply: async () => ({}) }, '../answered': { listIn: () => [] } },
  })
}

function aSaveThatMovesTheDashboardSendsThePageToTheNewAddress() {
  const at = (protocol, hostname, port) => ({ protocol, hostname, port })
  const moving = (moves_to) => { const fields = fieldsLoaded(); fields.heardDaemonRestart({ type: 'daemon.restart', state: 'restarting', waiting_for: [], moves_to }); return fields }
  const port = moving({ from: 1776, to: 1790 })
  assert.equal(port.restartMovesTo(at('http:', '192.168.1.5', '1776')), 'http://192.168.1.5:1790/', 'a page on the home network was not sent to its own host on the new port')
  assert.equal(port.restartMovesTo(at('http:', '127.0.0.1', '1776')), 'http://127.0.0.1:1790/', 'a page on this machine was not sent to the new port')
  assert.equal(port.restartMovesTo(at('https:', 'box.local', '1776')), 'https://box.local:1790/', 'a page reached over https by the machine\'s name lost its scheme or host')
  assert.equal(port.restartMovesTo(at('http:', '[::1]', '1776')), 'http://[::1]:1790/', 'an IPv6 page lost its brackets')
  assert.equal(port.restartMovesTo(at('https:', 'dash.example', '')), null, 'a page that came through a front on its own port was sent past the front to the daemon\'s port')
  assert.equal(port.restartMovesTo(at('https:', 'dash.example', '8443')), null, 'a page behind a front on another port was moved')
  assert.equal(moving(undefined).restartMovesTo(at('http:', '127.0.0.1', '1776')), null, 'the control failed: a restart that keeps the port sent the page elsewhere')
  for (const strange of ['http://127.0.0.1:1790/', 'javascript:alert(1)', { from: 1776, to: 1776 }, { from: 1776, to: 70000 }, { from: '1776', to: '1790' }, { from: 1776 }, 42]) {
    assert.equal(moving(strange).restartMovesTo(at('http:', '127.0.0.1', '1776')), null, 'the page would move on ' + JSON.stringify(strange))
  }
  const saved = fieldsLoaded()
  saved.heardASave('dashboard.port', { daemon_restart: true, restart: { state: 'scheduled', at: 1, waiting_for: [], moves_to: { from: 1776, to: 1790 } } })
  assert.equal(saved.restartMovesTo(at('http:', '127.0.0.1', '1776')), 'http://127.0.0.1:1790/', 'the save reply did not carry the port the dashboard moves to')
  console.log('PASS a save that moves the dashboard\'s port sends a page that reached it directly to its own host on the new port, and a page behind a front, or any malformed move, goes nowhere')
}

function theAppGoesThereInsteadOfRetryingTheOldAddress() {
  const app = require('node:fs').readFileSync(path.join(harness.src, 'App.tsx'), 'utf8')
  const again = app.slice(app.indexOf('const again = ('), app.indexOf('const open = ('))
  assert.ok(again.includes('restartMovesTo(window.location)') && again.includes('window.location.assign(movesTo)'), 'the page keeps retrying the old address after a restart that moved the dashboard')
  assert.ok(again.indexOf('window.location.assign(movesTo)') < again.indexOf('restartTries += 1'), 'the page retries the old address before it goes to the new one')
  const retry = again.slice(again.indexOf('restartTries < RESTART_TRIES'))
  assert.ok(retry.indexOf('aRestartIsUnderWay()') >= 0 && retry.indexOf('aRestartIsUnderWay()') < retry.indexOf('open(true'), 'the page retries a restart before it holds every answer to the daemon\'s signature')
  console.log('PASS a dropped stream during a restart that moves the dashboard goes to the new address instead of retrying the old one, and a plain restart is retried only under the daemon\'s signature')
}

aSaveThatMovesTheDashboardSendsThePageToTheNewAddress()
theAppGoesThereInsteadOfRetryingTheOldAddress()
