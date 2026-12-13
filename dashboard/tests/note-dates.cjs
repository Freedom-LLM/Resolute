const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, classed, mount } = require('./render.cjs')

const MODIFIED = Math.floor(Date.now() / 86400000) * 86400 - 1800
const DAY_IN_UTC = new Date(MODIFIED * 1000).toISOString().slice(0, 10)

function stubbed(answer) {
  const real = harness.placeholders(path.join(harness.src, 'daemon.ts'))
  return {
    ...real,
    DaemonError: class DaemonError extends Error {},
    reply: async request => answer(request),
    store: async (which, action) => answer({ type: 'store', store: which, action }),
    ok: async () => {},
    call: async () => [],
    watch: () => () => {},
    authorized: () => true,
    thisDevice: () => '',
  }
}

;(async () => {
  const stub = stubbed(request => {
    if (request.action === 'list') return { notes: [{ folder: '', title: 'Late', modified: MODIFIED, path: '/notes/Late.md' }] }
    if (request.action === 'folders') return { folders: [] }
    return {}
  })
  const module = harness.load(path.join(harness.src, 'components/Notes.tsx'), {
    level: 'admin',
    globals: {
      window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, dispatchEvent() {}, localStorage: { getItem: () => null, setItem() {}, removeItem() {} }, location: { hash: '', pathname: '/', search: '' } },
      document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
      navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0' },
      Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl, TextEncoder,
    },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': stub, './daemon': stub },
  })
  const tree = await mount(module.default, { onDirty() {} }).settle()
  const rows = classed(tree, 'noteRow__date')
  assert.equal(rows.length, 1, 'the control failed: the note was not listed: ' + textOf(tree).slice(0, 300))
  const shown = textOf(rows[0])
  assert.ok(shown.includes(DAY_IN_UTC), 'the control failed: the row does not show the day the note changed: ' + shown)
  assert.ok(/\bUTC\b/.test(shown), 'a note\'s date is the day in UTC and the row does not say so, beside a calendar that shows days where the page is: ' + shown)
  console.log('PASS note dates: a note changed late in the day is shown with the day in UTC, and the row says UTC (' + shown + ')')
})().catch(error => {
  console.error(error.stack || error.message)
  process.exitCode = 1
})
