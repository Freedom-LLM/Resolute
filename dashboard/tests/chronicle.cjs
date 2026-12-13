const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react: realReact, jsx: realJsx, textOf, mount } = require('./render.cjs')

const root = harness.src
const SESSION = 3
const OVERLAY = 9
const CHRONICLE_FOR = 18
const DAEMON = { reply: async () => ({}), authorize: async () => {}, renew: async () => {}, farewell: async () => {}, currentToken: () => 'accepted', stream: () => () => {}, ok: async () => ({}) }

function app(states, hash = '') {
  let index = 0
  const updates = []
  const replaced = []
  const jsx = (type, props) => ({ type, props })
  const react = {
    useState(initial) { const at = index++; return [at in states ? states[at] : typeof initial === 'function' ? initial() : initial, value => updates.push([at, value])] },
    useRef: value => ({ current: value }), useEffect() {}, useLayoutEffect() {}, useCallback: value => value, useMemo: value => value(),
  }
  const daemon = harness.placeholders(path.join(root, 'daemon.ts'), { DaemonError: Error, onPasswordAsked: () => () => {}, passwordToGive: () => null, ...DAEMON })
  const module = harness.load(path.join(root, 'App.tsx'), {
    level: 'admin',
    expose: '\nexports.pageLogic = PageApp;',
    globals: {
      window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, location: { hash, pathname: '/', search: '' }, history: { replaceState: (...args) => replaced.push(args) } },
      document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
    },
    imports: { react, 'react/jsx-runtime': { jsx, jsxs: jsx }, '../reachable': { useTimesReached: () => 0 }, './reachable': { useTimesReached: () => 1, reachedTheDaemon() {} }, '../submitOnce': { useSubmitOnce: () => work => work }, '../daemon': daemon, './daemon': daemon },
  })
  return { tree: module.pageLogic(), updates, replaced }
}

function nodes(tree) {
  if (tree === null || tree === undefined || typeof tree === 'boolean') return []
  if (Array.isArray(tree)) return tree.flatMap(nodes)
  if (typeof tree !== 'object') return [tree]
  return [tree, ...nodes(tree.props?.children)]
}

const named = (tree, name) => nodes(tree).filter(node => typeof node.type === 'function' && node.type.name === name)
const rail = tree => nodes(tree).find(node => typeof node.props?.onOpenChronicle === 'function')
const opened = (updates, session) => updates.some(([at, value]) => at === OVERLAY && value === 'chronicle') && updates.some(([at, value]) => at === CHRONICLE_FOR && value === session)

function menu() {
  const shown = app({ [SESSION]: 's_busy' })
  rail(shown.tree).props.onOpenChronicle()
  assert.ok(opened(shown.updates, 's_busy'), 'The left menu Chronicle does not open the Chronicle for the session on screen: ' + JSON.stringify(shown.updates))
  console.log('PASS menu: the left menu Chronicle opens the Chronicle of the session on screen')
}

function viewLog() {
  const shown = app({ [SESSION]: 's_busy' })
  rail(shown.tree).props.onViewLog('s_two')
  assert.ok(opened(shown.updates, 's_two'), 'View log on a session\'s menu does not open the Chronicle of that session: ' + JSON.stringify(shown.updates))
  console.log('PASS viewLog: View log on a session\'s menu opens the Chronicle of that session')
}

function fullPage() {
  const shown = app({ [SESSION]: 's_busy', [OVERLAY]: 'chronicle', [CHRONICLE_FOR]: 's_busy' })
  const pages = named(shown.tree, 'ChroniclePage')
  assert.equal(pages.length, 1, 'The Chronicle the menu opens is not the full Chronicle page: ' + JSON.stringify(nodes(shown.tree).filter(node => typeof node.type === 'function').map(node => node.type.name)))
  assert.equal(pages[0].props.session, 's_busy', 'The full Chronicle page the menu opens is not of the session the menu named')
  assert.equal(pages[0].props.seq, null, 'The menu opens the full page on a step nobody chose')
  assert.ok(!named(shown.tree, 'Overlay').some(node => node.props.title === 'Chronicle'), 'The menu opens a Chronicle panel in front of the page')
  assert.equal(rail(shown.tree).props.chronicleOpen, true, 'The left menu does not mark Chronicle as the page open')
  const elsewhere = app({ [SESSION]: 's_busy', [OVERLAY]: 'plugins', [CHRONICLE_FOR]: 's_busy' })
  assert.equal(named(elsewhere.tree, 'ChroniclePage').length, 0, 'the control failed: the Chronicle page is drawn while another page is open')
  console.log('PASS fullPage: the menu\'s Chronicle is the full Chronicle page for its session, marked open in the menu, with no panel in front')
}

async function noSession() {
  const shown = app({ [OVERLAY]: 'chronicle', [CHRONICLE_FOR]: null })
  assert.equal(named(shown.tree, 'ChroniclePage').length, 0, 'The Chronicle page is drawn for no session')
  assert.equal(named(shown.tree, 'NoSessionChosen').length, 1, 'With no session open, the menu\'s Chronicle does not say how to choose one')
  const sent = []
  const daemon = { reply: async request => { sent.push(request); return {} }, watch: () => () => {} }
  const page = harness.load(path.join(root, 'components/ChroniclePage.tsx'), {
    globals: { document: { addEventListener() {}, removeEventListener() {} } },
    imports: { react: realReact, 'react/jsx-runtime': realJsx, '../daemon': daemon },
  })
  const text = textOf(await mount(page.NoSessionChosen, { onClose() {} }).settle())
  assert.ok(text.includes(page.NO_SESSION_CHOSEN) && text.includes(page.HOW_TO_CHOOSE_ONE), 'The Chronicle with no session does not say there is none and how to choose one: ' + text)
  assert.match(page.HOW_TO_CHOOSE_ONE, /View log/, 'The way to choose a session does not name the menu item that opens one')
  assert.match(page.HOW_TO_CHOOSE_ONE, /New session/, 'The Chronicle with no session only points at a session list that is empty on a first run, and not at New session')
  assert.deepEqual(sent, [], 'The Chronicle with no session asks the daemon for something')
  console.log('PASS noSession: with no session open, the Chronicle says so and names how to choose one, and asks the daemon nothing')
}

function oneChronicleView() {
  assert.ok(!fs.existsSync(path.join(root, 'components/Chronicle.tsx')), 'A separate turn-by-turn Chronicle list is in the page source; the Chronicle has one view, the full page')
  const css = fs.readFileSync(path.join(root, 'styles.css'), 'utf8')
  const left = css.split('\n').filter(line => /^\.chron(\b|__)/.test(line) && !/^\.chronicle/.test(line))
  assert.deepEqual(left, [], 'Styles for a separate Chronicle list are in styles.css: ' + left.join(' '))
  const importers = []
  const walk = dir => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const at = path.join(dir, entry.name)
      if (entry.isDirectory()) walk(at)
      else if (/\.tsx?$/.test(entry.name) && /from '\.{1,2}\/(components\/)?Chronicle'/.test(fs.readFileSync(at, 'utf8'))) importers.push(path.relative(root, at))
    }
  }
  walk(root)
  assert.deepEqual(importers, [], 'A page file imports a separate Chronicle list')
  assert.ok(css.includes('.chroniclePage {'), 'the control failed: the full page\'s styles were not found')
  console.log('PASS oneChronicleView: no separate turn-by-turn list, styles or imports exist beside the full page')
}

function overARoute() {
  const routed = app({ [SESSION]: 's_busy' }, '#chronicle/s_old/7')
  assert.equal(named(routed.tree, 'ChroniclePage').length, 1, 'the control failed: a #chronicle route did not open the page')
  rail(routed.tree).props.onOpenChronicle()
  assert.equal(routed.replaced.length, 1, 'The menu opens a second Chronicle page under the one a link opened, instead of closing it')
  assert.ok(opened(routed.updates, 's_busy'), 'The menu over a linked Chronicle page does not open the session on screen')
  const plain = app({ [SESSION]: 's_busy' })
  rail(plain.tree).props.onOpenChronicle()
  assert.equal(plain.replaced.length, 0, 'the control failed: the menu rewrote the address with no Chronicle link open')
  console.log('PASS overARoute: the menu over a Chronicle page a link opened closes that one and opens the session on screen')
}

async function main() {
  menu()
  viewLog()
  fullPage()
  await noSession()
  oneChronicleView()
  overARoute()
  console.log('chronicle: 6 checks')
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
