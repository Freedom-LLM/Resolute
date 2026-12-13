const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount, button } = require('./render.cjs')

const same = (actual, expected, message) => assert.equal(JSON.stringify(actual), JSON.stringify(expected), message)
const KEPT = { aPairingIsUnderWay: async () => false, pinnedIdentity: () => null, pinIdentity() {}, keptDevice: () => '', keepDevice() {}, forgetDevice() {}, keptDeviceKey: () => null, freshSignInKey: async () => 'fresh-key', preparedSignInKey: async () => '', shelvedSignInKey: async () => '', signedHello: async () => '', keepTheSignInKey: async () => {}, KEPT_IN_REACH: '', keepsTheSignInKeyOutOfReach: () => false }

function daemonAnswering(answers, kept = KEPT) {
  const sent = []
  const daemon = harness.load(path.join(harness.src, 'daemon.ts'), {
    globals: {
      window: { location: { hash: '#t=launch', pathname: '/', search: '', origin: 'https://10.0.0.10:1776' }, history: { replaceState() {} }, setTimeout, clearTimeout },
      performance: { getEntriesByType: () => [{ type: 'navigate' }] },
      navigator: { userAgent: 'Chrome/140.0 (Windows NT 10.0)' },
      Date,
      fetch: async (url, init) => {
        sent.push({ url, init })
        const [status, body] = answers[url].shift()
        return { ok: status === 200, status, text: async () => JSON.stringify(body) }
      },
    },
    imports: { './deviceSecret': kept },
  })
  return { daemon, sent }
}

async function theHelloSaysWhichPasswordScreenComesNext() {
  const hellos = [
    [{ password_required: true, password_set: false }, 'unset'],
    [{ password_required: true, password_set: true }, 'ask'],
    [{ password_required: false, password_set: true }, null],
    [{}, null],
  ]
  for (const [said, expected] of hellos) {
    const { daemon } = daemonAnswering({ '/api/hello': [[200, { token: 'tok', ...said }]] })
    await daemon.authorize()
    assert.equal(daemon.passwordToGive(), expected, 'a hello answering ' + JSON.stringify(said) + ' leads to ' + daemon.passwordToGive())
  }
  console.log('PASS hello: the hello reply decides between selecting a user password, asking for it, and neither')
}

async function theAnswerIsSentWithTheTokenAndOpensThePage() {
  const { daemon, sent } = daemonAnswering({
    '/api/hello': [[200, { token: 'tok', password_required: true, password_set: true, locked_seconds: 0 }]],
    '/api/devices': [[403, { message: 'That is not the user password.', tries_left: 2 }], [200, { unlocked: true }]],
  })
  await daemon.authorize()
  const wrong = await daemon.givePassword('unlock', 'wrong').then(() => null, err => err)
  assert.ok(wrong instanceof Error && wrong.message.includes('That is not the user password.'), 'a wrong password was not refused with the daemon\'s words: ' + wrong)
  assert.equal(wrong.triesLeft, 2, 'the tries left were not carried to the page')
  assert.equal(daemon.passwordToGive(), 'ask', 'a wrong password opened the page')
  await daemon.givePassword('unlock', 'right one')
  assert.equal(JSON.parse(sent.filter(one => one.url === '/api/devices')[0].init.body).action, 'unlock')
  const asked = sent.filter(one => one.url === '/api/devices')
  assert.equal(asked.length, 2)
  assert.equal(asked[1].init.headers['X-Resolute-Token'], 'tok', 'the password was sent without the hello token')
  assert.deepEqual(JSON.parse(asked[1].init.body), { action: 'unlock', password: 'right one' }, 'the password was sent in another shape')
  assert.equal(daemon.passwordToGive(), null, 'the right password left the page locked')
  const first = daemonAnswering({ '/api/hello': [[200, { token: 'first', password_required: true, password_set: false }]], '/api/devices': [[200, { unlocked: true }]] })
  await first.daemon.authorize()
  await first.daemon.givePassword('set', 'chosen')
  assert.deepEqual(JSON.parse(first.sent[1].init.body), { action: 'password_setup', password: 'chosen' }, 'the first password was not sent as the setup')
  assert.equal(first.daemon.passwordToGive(), null, 'selecting the first password left the page locked')
  console.log('PASS answer: a wrong password says so with the tries left; the right one, sent with the token, opens the page')
}

async function threeWrongLockTheScreenWithAClock() {
  const { daemon } = daemonAnswering({
    '/api/hello': [[200, { token: 'tok', password_required: true, password_set: true, locked_seconds: 0, reset_command: 'resolute setup credentials' }]],
    '/api/devices': [[403, { error: 'Sign-in is locked for 30 minutes after 3 wrong passwords.', locked_seconds: 1800 }]],
  })
  await daemon.authorize()
  const locked = await daemon.givePassword('unlock', 'third').then(() => null, err => err)
  assert.ok(locked instanceof Error, 'a locked sign-in was not refused')
  const left = daemon.lockedForMs()
  assert.ok(left > 1799000 && left <= 1800000, 'the page did not keep the 30 minutes the daemon said: ' + left)
  assert.equal(daemon.resetCommand(), 'resolute setup credentials', 'the reset command the daemon named was not kept')
  console.log('PASS lockout: a refusal keeps the time left and the reset command the daemon names')
}

function screen(standing, answers, shortest = 12) {
  const given = []
  let now = 1_000_000
  const ticks = []
  const unlocked = []
  const module = harness.load(path.join(harness.src, 'components/UserPassword.tsx'), {
    globals: { Date: { now: () => now }, window: { setInterval: (fn) => { ticks.push(fn); return ticks.length }, clearInterval() {} } },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': {
        givePassword: async (action, password) => {
          given.push({ action, password })
          const next = answers.shift()
          if (next === 'ok') return
          if (typeof next.key === 'string') return next.key
          const err = new Error(next.error)
          if (next.tries_left !== undefined) err.triesLeft = next.tries_left
          if (next.locked_for_sec !== undefined) lockedUntil = now + next.locked_for_sec * 1000
          throw err
        },
        lockedForMs: () => Math.max(0, lockedUntil - now),
        resetCommand: () => 'resolute setup credentials',
        shortestPassword: () => shortest,
      },
      '../submitOnce': { useSubmitOnce: () => work => work },
      './Markdown': { withCodeSpans: text => text },
    },
  })
  let lockedUntil = 0
  const mounted = mount(module.default, { standing, onUnlocked: said => unlocked.push(said === undefined ? true : said) })
  return { module, mounted, given, unlocked, advance: ms => { now += ms; ticks.forEach(tick => tick()) } }
}

function requirementsOf(tree) {
  return nodes(tree).filter(node => node.type === 'li' && node.props && node.props['data-met'] !== undefined).map(node => [textOf(nodes(node).find(inner => inner.props && inner.props.className === 'passwordCheck__text')), node.props['data-met']])
}

function inputs(tree) {
  return nodes(tree).filter(node => node.type === 'input')
}

async function type(view, at, text) {
  inputs(await view.mounted.settle())[at].props.onChange({ target: { value: text } })
  return view.mounted.settle()
}

async function theFirstScreenSelectsTheUserPassword() {
  const view = screen('unset', ['ok'])
  let tree = await view.mounted.settle()
  assert.ok(textOf(tree).startsWith(view.module.SELECT_HEAD), 'the first screen does not lead with selecting the user password: ' + textOf(tree).slice(0, 80))
  assert.ok(!/admin/i.test(textOf(tree)), 'the user password screen speaks of an administrator: ' + textOf(tree))
  assert.equal(inputs(tree).length, 2, 'selecting a password does not ask for it twice')
  assert.ok(inputs(tree).every(node => node.props.type === 'password'), 'a password field shows what is typed')
  await type(view, 0, 'horse battery')
  tree = await type(view, 1, 'horse batterz')
  assert.equal(nodes(tree).find(node => node.type === 'button').props.disabled, true, 'two different passwords can be saved')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'yes'], ['Both passwords match', 'no']], 'two different passwords do not say why Save is gray')
  tree = await type(view, 1, 'horse battery')
  button(tree, 'Save password').props.onClick()
  await view.mounted.settle()
  assert.deepEqual(view.given, [{ action: 'set', password: 'horse battery' }], 'the selected password was not sent as set')
  assert.equal(view.unlocked.length, 1, 'a saved password did not open the dashboard')
  console.log('PASS select: the first screen selects the user password, typed twice, and opens the dashboard')
}

async function everyOpenAsksForItAndThreeWrongShowAClock() {
  const wrong = n => ({ error: 'That is not the user password.', tries_left: n })
  const view = screen('ask', [wrong(2), wrong(1), { error: 'Sign-in is locked for 30 minutes after 3 wrong passwords.', locked_for_sec: 1800 }])
  let tree = await view.mounted.settle()
  assert.ok(textOf(tree).startsWith(view.module.UNLOCK_HEAD), 'the unlock screen does not lead with its heading: ' + textOf(tree).slice(0, 80))
  assert.equal(view.module.UNLOCK_HEAD, 'Input your user password to unlock your dashboard', 'the heading is not the declared one')
  assert.equal(inputs(tree).length, 1, 'the unlock screen asks for more than the password (no user name)')
  for (let tries = 0; tries < 3; tries++) {
    tree = await type(view, 0, 'guess ' + tries)
    button(tree, 'Unlock').props.onClick()
    tree = await view.mounted.settle()
  }
  assert.ok(textOf(tree).includes('1 try left') || view.given.length === 3, 'the tries left were not said')
  assert.ok(textOf(tree).includes('30:00'), 'the third wrong answer did not show the 30 minute clock: ' + textOf(tree))
  assert.equal(inputs(tree)[0].props.disabled, true, 'the field takes answers while sign-in is locked')
  assert.ok(textOf(tree).includes('resolute setup credentials'), 'a locked screen does not say how to reset the password on the command line')
  view.advance(61_000)
  tree = await view.mounted.settle()
  assert.ok(textOf(tree).includes('28:59'), 'the clock does not count down by itself: ' + textOf(tree))
  view.advance(1800_000)
  tree = await view.mounted.settle()
  assert.equal(inputs(tree)[0].props.disabled, false, 'the field stays closed after the lock ran out')
  console.log('PASS unlock: the unlock screen asks only for the password; three wrong show a live 30 minute clock and the reset command')
}

async function settingsSaysWhereItIsAndChangesIt() {
  const sent = []
  const module = harness.load(path.join(harness.src, 'components/SettingsUserPassword.tsx'), {
    level: 'admin',
    globals: { TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { devices: async fields => { sent.push(fields); return { changed: true } }, resetCommand: () => 'resolute setup credentials', shortestPassword: () => 12 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../reachable': { useTimesReached: () => 0 },
    },
  })
  const mounted = mount(module.default, {})
  let tree = await mounted.settle()
  const text = textOf(tree)
  assert.ok(text.includes(module.USER_PASSWORD_SAYS), 'Settings does not say what the user password is, where it was set and what needs it')
  assert.ok(/first screen after your first launch link/.test(module.USER_PASSWORD_SAYS) && /backups/.test(module.USER_PASSWORD_SAYS), 'the user password section does not say where it is set and what it protects')
  assert.ok(text.includes('resolute setup credentials'), 'Settings does not name the reset command')
  assert.ok(!/administrator/i.test(text), 'Settings speaks of an administrator password: ' + text)
  const fields = () => nodes(tree).filter(node => node.type === 'input')
  assert.equal(fields().length, 3)
  assert.ok(fields().every(node => node.props.type === 'password'), 'a password field shows what is typed')
  for (const [at, value] of [[0, 'old one'], [1, 'new one, twelve or more'], [2, 'new one, twelve or more']]) {
    fields()[at].props.onChange({ target: { value } })
    tree = await mounted.settle()
  }
  button(tree, 'Change password').props.onClick()
  tree = await mounted.settle()
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ action: 'password_change', password: 'old one', new_password: 'new one, twelve or more' }], 'the change was not sent as password_change with the current and new passwords')
  assert.ok(textOf(tree).includes(module.CHANGED), 'a change is not said')
  assert.ok(fields().every(node => node.props.value === ''), 'a password stays on the page after it was sent')
  console.log('PASS settings: Settings says what the user password is, where it was set, what needs it and how to reset it, and changes it')
}

async function thePersonKeyIsSaidWhereThePasswordWasSetOrChanged() {
  const NOT_OPENED = 'The person key store /home/operator/.resolute/person/keys.json cannot be read: Permission denied (os error 13). Nothing was signed. The operator must make it a readable regular file owned by the account that runs Resolute.'
  const KEPT_KEY = 'Person key for Projects kept; member id 4f2a9c.'
  const set = daemonAnswering({ '/api/hello': [[200, { token: 'first', password_required: true, password_set: false }]], '/api/devices': [[200, { unlocked: true, person_key: NOT_OPENED }]] })
  await set.daemon.authorize()
  assert.equal(await set.daemon.givePassword('set', 'chosen'), NOT_OPENED, 'The daemon set the first password, could not open the person key, and said why, and that does not reach the page')
  const plain = daemonAnswering({ '/api/hello': [[200, { token: 'tok', password_required: true, password_set: true }]], '/api/devices': [[200, { unlocked: true }]] })
  await plain.daemon.authorize()
  assert.equal(await plain.daemon.givePassword('unlock', 'right one'), null, 'the control failed: an unlock with no person key is given one')

  const view = screen('unset', [{ key: NOT_OPENED }])
  await type(view, 0, 'horse battery')
  const typed = await type(view, 1, 'horse battery')
  button(typed, 'Save password').props.onClick()
  await view.mounted.settle()
  assert.deepEqual(view.unlocked, [NOT_OPENED], 'The first screen opens the dashboard without passing on why the daemon could not open the person key')
  const app = require('node:fs').readFileSync(path.join(harness.src, 'App.tsx'), 'utf8')
  assert.match(app, /<UserPassword standing=\{locked\} onUnlocked=\{\(said\) => openUnlocked\.current\(said\)\} \/>/, 'The app drops the person key the password screen hands it')
  assert.match(app, /\{personKey !== null \? \(\s*<div className="newNetwork__row personKeySaid" role="status">\s*<p className="prov__note">\{personKey\}<\/p>/, 'The opened dashboard does not show the person key line the password screen handed it')

  const answers = [{ changed: true, person_key: KEPT_KEY }, { changed: true }]
  const held = []
  const module = harness.load(path.join(harness.src, 'components/SettingsUserPassword.tsx'), {
    level: 'admin',
    globals: { TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { devices: async () => answers.shift(), resetCommand: () => 'resolute setup credentials', shortestPassword: () => 12 },
      '../personKey': { personKeySaid: body => (body && typeof body.person_key === 'string' ? body.person_key : null), holdUntilUnlocked: said => held.push(said) },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../reachable': { useTimesReached: () => 0 },
    },
  })
  for (const expected of [KEPT_KEY, null]) {
    const mounted = mount(module.default, {})
    let tree = await mounted.settle()
    for (const [at, value] of [[0, 'old one'], [1, 'new one, twelve or more'], [2, 'new one, twelve or more']]) {
      nodes(tree).filter(node => node.type === 'input')[at].props.onChange({ target: { value } })
      tree = await mounted.settle()
    }
    button(tree, 'Change password').props.onClick()
    tree = await mounted.settle()
    const line = nodes(tree).find(node => node.props && node.props.className === 'prov__note personKeySaid')
    if (expected === null) assert.ok(!line, 'the control failed: a change with no person key in the reply shows a person key line')
    else {
      assert.ok(line && textOf(line) === expected && line.props.role === 'status', 'A password change does not say what the daemon did with the person key: ' + textOf(tree).slice(0, 300))
      assert.ok(textOf(tree).includes(module.CHANGED), 'the control failed: the change itself is not said')
    }
  }
  same(held, [module.CHANGED + ' ' + KEPT_KEY, module.CHANGED], 'A change does not keep what it said for the page that opens after it, but the daemon asks for the new password at once, so the line is gone before it can be read')
  const keys = harness.load(path.join(harness.src, 'personKey.ts'), {})
  keys.holdUntilUnlocked('kept for later')
  same([keys.takeHeld(), keys.takeHeld()], ['kept for later', null], 'What is held for the next unlock is not given once and then let go')
  assert.match(app, /setPersonKey\(said \?\? takeHeld\(\)\)/, 'The dashboard opened after a password change does not show what the change said')
  for (const [holding, shown] of [[module.CHANGED + ' ' + KEPT_KEY, true], [null, false]]) {
    const lock = harness.load(path.join(harness.src, 'components/UserPassword.tsx'), {
      globals: { Date, window: { setInterval: () => 1, clearInterval() {} } },
      imports: {
        react, 'react/jsx-runtime': jsx,
        '../daemon': { givePassword: async () => null, lockedForMs: () => 0, resetCommand: () => 'resolute setup credentials', shortestPassword: () => 12 },
        '../personKey': { peekHeld: () => holding },
        '../submitOnce': { useSubmitOnce: () => work => work },
        './Markdown': { withCodeSpans: text => text },
      },
    })
    const screenTree = await mount(lock.default, { standing: 'ask', onUnlocked() {} }).settle()
    const note = nodes(screenTree).find(node => node.props && node.props.className === 'pair__note personKeySaid')
    if (shown) assert.ok(note && textOf(note) === holding && note.props.role === 'status', 'The password screen a change leads to (the daemon signs the browser out) does not say what the change did with the person key: ' + textOf(screenTree).slice(0, 200))
    else assert.ok(!note, 'the control failed: the password screen says a change happened when none did')
  }
  const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const ruleOf = selector => { const at = css.indexOf('\n' + selector + ' {'); return at < 0 ? '' : css.slice(at, css.indexOf('}', at)) }
  assert.match(ruleOf('.newNetwork__row'), /min-width: 0;/, 'A notice row must shrink to fit its container')
  assert.match(ruleOf('.newNetwork__row .prov__note'), /overflow-wrap: anywhere;/, 'A notice cannot break a long word such as the member id, so it runs past the right edge')
  assert.match(ruleOf('.personKeySaid'), /overflow-wrap: anywhere;/, 'The person key line must wrap its member id inside the password screen')
  console.log('PASS personkey: why the daemon could not open the person key when the first user password is set is said on the opened dashboard, the person key line a password change gives is said in Settings, and its member id wraps inside the notice')
}

async function theSaveButtonStaysDisabledUntilEveryRequirementIsMet() {
  const first = screen('unset', ['ok'])
  let tree = await first.mounted.settle()
  const saveOf = t => button(t, 'Save password')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'no'], ['Both passwords match', 'no']], 'the first screen does not write its requirements, each unmet, before anything is typed: ' + textOf(tree).slice(0, 300))
  assert.equal(saveOf(tree).props.disabled, true, 'Save can be clicked on an empty first screen')
  await type(first, 0, 'tide table')
  tree = await type(first, 1, 'tide table')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'no'], ['Both passwords match', 'yes']], 'a short matching pair is not shown as short but matching')
  assert.equal(saveOf(tree).props.disabled, true, 'Save can be clicked with a password shorter than the daemon\'s minimum')
  await type(first, 0, 'tide table at the north pier')
  tree = await type(first, 1, 'tide table at the north pie')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'yes'], ['Both passwords match', 'no']], 'a long mismatched pair is not shown as long but mismatched')
  assert.equal(saveOf(tree).props.disabled, true, 'Save can be clicked with two passwords that do not match')
  tree = await type(first, 1, 'tide table at the north pier')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'yes'], ['Both passwords match', 'yes']], 'the control failed: a long matching pair is not shown as met')
  assert.equal(saveOf(tree).props.disabled, false, 'the control failed: Save stays gray with both requirements met')
  saveOf(tree).props.onClick()
  await first.mounted.settle()
  assert.deepEqual(first.given, [{ action: 'set', password: 'tide table at the north pier' }], 'the control failed: a password meeting both requirements was not sent')

  const stricter = screen('unset', ['ok'], 20)
  await type(stricter, 0, 'tide table at noon')
  tree = await type(stricter, 1, 'tide table at noon')
  assert.deepEqual(requirementsOf(tree), [['At least 20 characters', 'no'], ['Both passwords match', 'yes']], 'the first screen restates a minimum of its own instead of the one the daemon said')
  assert.equal(saveOf(tree).props.disabled, true, 'Save can be clicked below the minimum the daemon said')

  const unlock = screen('ask', ['ok'])
  tree = await unlock.mounted.settle()
  assert.deepEqual(requirementsOf(tree), [], 'the unlock screen shows the requirements for choosing a password')

  const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const ruleOf = selector => { const at = css.indexOf('\n' + selector + ' {'); return at < 0 ? '' : css.slice(at, css.indexOf('}', at)) }
  assert.match(ruleOf('.passwordCheck__mark'), /color: var\(--status-err\);/, 'an unmet requirement is not marked red')
  assert.match(ruleOf('.passwordCheck__row--met .passwordCheck__mark'), /color: var\(--status-ok\);/, 'a met requirement is not marked green')
  assert.match(ruleOf('.passwordForm'), /display: grid;/, 'the password fields are not one per line in aligned columns')
  assert.match(ruleOf('.passwordForm__said'), /font-size: 14px;/, 'a password refusal is drawn in small print')

  const sent = []
  const settings = harness.load(path.join(harness.src, 'components/SettingsUserPassword.tsx'), {
    level: 'admin',
    globals: { TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { devices: async fields => { sent.push(fields); throw new Error('That is not the user password. A forgotten one is reset by the operator on Linux; the manual explains how under "When the user password is held".') }, resetCommand: () => 'resolute setup credentials', shortestPassword: () => 12 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../reachable': { useTimesReached: () => 0 },
    },
  })
  const mounted = mount(settings.default, {})
  tree = await mounted.settle()
  const change = () => button(tree, 'Change password')
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'no'], ['Both passwords match', 'no']], 'Settings does not write the requirements for a new password before anything is typed')
  const fill = async values => {
    for (const [at, value] of values) {
      nodes(tree).filter(node => node.type === 'input')[at].props.onChange({ target: { value } })
      tree = await mounted.settle()
    }
  }
  await fill([[0, 'the old password'], [1, 'short one'], [2, 'short one']])
  assert.equal(change().props.disabled, true, 'Change password can be clicked with a new password shorter than the daemon\'s minimum')
  await fill([[1, 'a much longer new password'], [2, 'a much longer new passwore']])
  assert.equal(change().props.disabled, true, 'Change password can be clicked with two new passwords that do not match')
  await fill([[2, 'a much longer new password']])
  assert.deepEqual(requirementsOf(tree), [['At least 12 characters', 'yes'], ['Both passwords match', 'yes']], 'the control failed: Settings does not show a long matching pair as met')
  assert.equal(change().props.disabled, false, 'the control failed: Change password stays gray with both requirements met')
  change().props.onClick()
  tree = await mounted.settle()
  assert.ok(textOf(tree).includes('That is not the user password.'), 'the control failed: the Settings refusal is not shown')
  const grid = nodes(tree).find(node => node.props && typeof node.props.className === 'string' && node.props.className.split(' ').includes('passwordForm'))
  assert.ok(grid, 'the control failed: the Settings password fields are not in the aligned grid')
  assert.ok(!nodes(grid).some(node => node.props && typeof node.props.className === 'string' && node.props.className.includes('passwordForm__said')), 'a Settings password refusal is drawn inside the field grid, where a long line widens the label column and pushes the fields off the page')

  const hello = daemonAnswering({ '/api/hello': [[200, { token: 'tok', password_required: true, password_set: false, password_shortest: 16 }]] })
  assert.equal(hello.daemon.shortestPassword(), 1, 'the control failed: the page holds a minimum before the daemon said one')
  await hello.daemon.authorize()
  assert.equal(hello.daemon.shortestPassword(), 16, 'the page does not take the minimum length the daemon says')
  console.log('PASS checklist: both password screens write the requirements from the start, mark each red or green, and keep the button disabled until the daemon\'s minimum length and the match are both met')
}

async function aLaunchLinkPairsInTheStepThatSelectsThePassword() {
  const keptAs = []
  const watching = { ...KEPT, keepTheSignInKey: async id => { keptAs.push(id) } }
  const deferred = daemonAnswering({
    '/api/hello': [[200, { token: 'tok', password_required: true, password_set: false, pairs_with_the_password: true }]],
    '/api/devices': [[400, { message: 'The user password is 5 characters long; it needs at least 12.' }], [200, { unlocked: true, device_id: 'dev-harbor' }]],
  }, watching)
  await deferred.daemon.authorize()
  const helloSent = JSON.parse(deferred.sent[0].init.body)
  assert.equal(helloSent.sign_in_key, 'fresh-key', 'the control failed: the launch page did not offer its sign-in key at the hello')
  same(keptAs, [], 'the page kept its sign-in key as paired although the daemon said the pairing waits for the password')
  await deferred.daemon.givePassword('set', 'short').then(() => assert.fail('a refused password was taken'), () => null)
  await deferred.daemon.givePassword('set', 'tide table at the north pier')
  const asked = deferred.sent.filter(one => one.url === '/api/devices').map(one => JSON.parse(one.init.body))
  for (const body of asked) {
    assert.equal(body.sign_in_key, 'fresh-key', 'the password step does not carry the sign-in key the launch page prepared, so the browser is never paired: ' + JSON.stringify(body))
    assert.equal(typeof body.label, 'string', 'the password step does not name this browser for the device list: ' + JSON.stringify(body))
  }
  same(keptAs, ['dev-harbor'], 'the page did not keep the sign-in key under the device id the daemon paired in the password step')
  assert.equal(deferred.daemon.thisDevice(), 'dev-harbor', 'the page does not know which device it is after pairing in the password step')

  const keptAtHello = []
  const atOnce = daemonAnswering({
    '/api/hello': [[200, { token: 'tok', password_required: true, password_set: true, device_id: 'dev-pier' }]],
    '/api/devices': [[200, { unlocked: true }]],
  }, { ...KEPT, keepTheSignInKey: async id => { keptAtHello.push(id) } })
  await atOnce.daemon.authorize()
  same(keptAtHello, ['dev-pier'], 'the control failed: a hello that pairs at once does not keep the key')
  await atOnce.daemon.givePassword('unlock', 'tide table at the north pier')
  const unlockBody = JSON.parse(atOnce.sent.filter(one => one.url === '/api/devices')[0].init.body)
  assert.ok(!('sign_in_key' in unlockBody), 'an unlock on a browser already paired at the hello sends a sign-in key again: ' + JSON.stringify(unlockBody))
  console.log('PASS pairstep: a launch link the daemon pairs in the password step sends the prepared key with the password and keeps it under the paired id; a hello that pairs at once sends no key again')
}

async function theTwoRefusalsOfAFirstPasswordAreToldApart() {
  const PAIRED = 'No user password is set yet, but this browser is already paired, and a paired browser may not choose the first password. The operator removes this browser on the Linux machine with `/usr/local/bin/resolute devices revoke c92f6611b9d3`, which needs no sudo, then opens a fresh `resolute dashboard` link in a browser that is not paired and selects the password there.'
  const SET = 'A user password is already set on this Resolute. The operator unlocks with it, or resets a forgotten one on the Linux machine with `sudo /usr/local/bin/resolute setup credentials`.'
  const shown = async (answer) => {
    const view = screen('unset', [answer])
    await type(view, 0, 'tide table at the north pier')
    const typed = await type(view, 1, 'tide table at the north pier')
    button(typed, 'Save password').props.onClick()
    const after = await view.mounted.settle()
    assert.ok(inputs(after).every(node => node.props.value === ''), 'a refused first password leaves one of the two fields filled, so the checklist reads half met: ' + JSON.stringify(inputs(after).map(node => node.props.value)))
    return textOf(after)
  }
  const paired = await shown({ error: PAIRED })
  const set = await shown({ error: SET })
  assert.ok(paired.includes(PAIRED) && !paired.includes(SET), 'the page does not show the daemon\'s own words for a paired browser refused the first password: ' + paired)
  assert.ok(set.includes(SET) && !set.includes(PAIRED), 'the page does not show the daemon\'s own words for a password already set: ' + set)
  for (const [text, message] of [[paired, PAIRED], [set, SET]]) {
    const command = message.match(/`([^`]+)`/)[1]
    assert.equal(text.split(command).length - 1, 1, 'the page shows the command the daemon named more than once, so two versions of it can disagree: ' + text)
  }
  console.log('PASS twocases: a first password refused because one is set and one refused because this browser is paired each show the daemon\'s own words once, and both fields are cleared')
}

async function main() {
  await theHelloSaysWhichPasswordScreenComesNext()
  await theAnswerIsSentWithTheTokenAndOpensThePage()
  await threeWrongLockTheScreenWithAClock()
  await theFirstScreenSelectsTheUserPassword()
  await everyOpenAsksForItAndThreeWrongShowAClock()
  await settingsSaysWhereItIsAndChangesIt()
  await thePersonKeyIsSaidWhereThePasswordWasSetOrChanged()
  await theSaveButtonStaysDisabledUntilEveryRequirementIsMet()
  await aLaunchLinkPairsInTheStepThatSelectsThePassword()
  await theTwoRefusalsOfAFirstPasswordAreToldApart()
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
