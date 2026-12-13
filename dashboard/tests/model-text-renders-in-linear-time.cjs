const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, mount, textOf } = require('./render.cjs')

const WITHIN_MS = 1500

function timed(work) {
  const started = process.hrtime.bigint()
  const value = work()
  return { value, ms: Number(process.hrtime.bigint() - started) / 1e6 }
}

async function rendered(markdown, text, chat) {
  const started = process.hrtime.bigint()
  const tree = await mount(markdown, { text, chat }).settle()
  return { tree, ms: Number(process.hrtime.bigint() - started) / 1e6 }
}

const ROWS = [
  { name: 'a heading of spaces with no closing hashes', chat: false, hostile: '# a' + ' '.repeat(100000) + 'x', ordinary: '# a' + ' word'.repeat(20000) + 'x', shows: 'x' },
  { name: 'an opening tag followed by spaces and no >', chat: true, hostile: 'see <a' + ' '.repeat(4000) + 'end', ordinary: 'see <b>' + 'word '.repeat(800) + '</b> end', shows: 'end' },
  { name: 'many opening tags that never close', chat: true, hostile: '<b>'.repeat(32000) + 'end', ordinary: '<b>x</b>'.repeat(12000) + 'end', shows: 'end' },
  { name: 'a run of [ with no ]', chat: false, hostile: '['.repeat(200000) + 'end', ordinary: '[a](b) '.repeat(28000) + 'end', shows: 'end' },
  { name: 'a run of [ with no ] in chat', chat: true, hostile: '['.repeat(200000) + 'end', ordinary: '[a](b) '.repeat(28000) + 'end', shows: 'end' },
  { name: 'links opened with ]( that never close', chat: false, hostile: '[a]('.repeat(50000) + 'end', ordinary: '[a](b) '.repeat(28000) + 'end', shows: 'end' },
  { name: 'a run of [ closed once at the very end', chat: false, hostile: '['.repeat(100000) + ']end', ordinary: '[a](b) '.repeat(14000) + 'end', shows: 'end' },
  { name: 'a link whose address is padded with spaces', chat: false, hostile: '[a](x' + ' '.repeat(100000) + 'x) end', ordinary: '[a](x' + 'x'.repeat(100000) + 'x) end', shows: 'end' },
  { name: 'a table divider of dashes that is not one', chat: false, hostile: 'a | b\n' + '-'.repeat(60000) + 'x', ordinary: 'a | b\n' + '-'.repeat(60000), shows: 'a | b' },
  { name: 'code with block comments that never close', chat: true, hostile: '```js\n' + '/* '.repeat(100000) + '\n```', ordinary: '```js\n' + '/**/ '.repeat(60000) + '\n```', shows: '/*' },
]

async function main() {
  const markdown = harness.load(path.join(harness.src, 'components/Markdown.tsx'), {
    globals: { String, Array, Math, RegExp, Map },
    imports: { react, 'react/jsx-runtime': jsx },
  }).default

  const slow = []
  for (const row of ROWS) {
    const control = await rendered(markdown, row.ordinary, row.chat)
    assert.ok(control.ms < WITHIN_MS, 'the control failed: ' + row.ordinary.length + ' characters of ordinary text took ' + control.ms.toFixed(0) + ' ms, so the bound below measures the machine, not the renderer')
    const hostile = await rendered(markdown, row.hostile, row.chat)
    assert.ok(textOf(hostile.tree).includes(row.shows), row.name + ': the text was not drawn at all')
    const said = row.name + ': ' + row.hostile.length + ' characters in ' + hostile.ms.toFixed(0) + ' ms (ordinary text ' + control.ms.toFixed(0) + ' ms)'
    if (hostile.ms < WITHIN_MS) console.log('PASS ' + said)
    else slow.push(said)
  }
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'))

  const canvas = harness.load(path.join(harness.src, 'components/Canvas.tsx'), {
    level: 'admin',
    globals: { window: { setTimeout, clearTimeout, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} } },
    imports: {
      react,
      'react/jsx-runtime': jsx,
      '../reachable': { useTimesReached: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => work },
      '../daemon': daemon,
      './SettingsFields': { readSettings: async () => ({}) },
    },
    expose: '\nexports.plainly = plainly',
  })
  const control = timed(() => canvas.plainly('Refused. ' + 'word '.repeat(20000) + 'end.'))
  assert.equal(control.value, 'refused. ' + 'word '.repeat(20000) + 'end', 'the control failed: a notice did not lose its closing full stop')
  assert.ok(control.ms < WITHIN_MS, 'the control failed: ordinary notice text took ' + control.ms.toFixed(0) + ' ms')
  const dots = timed(() => canvas.plainly('refused ' + '.'.repeat(100000) + 'x'))
  assert.equal(dots.value, 'refused ' + '.'.repeat(100000) + 'x', 'a notice ending in a letter lost text it does not end with')
  const said = 'a notice quoting a run of dots: 100000 dots compared in ' + dots.ms.toFixed(0) + ' ms (ordinary text ' + control.ms.toFixed(0) + ' ms)'
  if (dots.ms < WITHIN_MS) console.log('PASS ' + said)
  else slow.push(said)
  assert.deepEqual(slow, [], 'model text took longer than ' + WITHIN_MS + ' ms to draw, against ordinary text of the same size; the view that shows it, with its approve and stop controls, freezes for as long:\n' + slow.join('\n'))
}

main().catch(err => {
  console.error(err && err.stack ? err.stack : err)
  process.exit(1)
})
