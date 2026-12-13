const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const GLOBALS = { document: { documentElement: { style: { setProperty() {} } } }, window: { setTimeout: () => 0, clearTimeout: () => {} }, String, Array, JSON, Promise, Object, Number, Intl, Set, Map, WeakMap, Error }

function daemon({ agents, held = {}, lists = {}, plain = {} }) {
  const sent = []
  const stub = {
    sent,
    reply: async request => {
      sent.push(request)
      if (request.type === 'agents') return agents
      if (request.type === 'settings') {
        return {
          settings: request.keys.map(key => {
            if (key in lists) return { key, value: lists[key], secret: false, set: lists[key].length > 0 }
            if (key in plain) return { key, value: plain[key], secret: false, set: plain[key] !== null }
            return { key, value: null, secret: true, held: held[key] === true, set: held[key] === true }
          }),
        }
      }
      if (request.type === 'setting.set_list') return { revision: 3, daemon_restart: true }
      if (request.type === 'secret.set') return { revision: 3, daemon_restart: true }
      if (request.type === 'setting.set') {
        if (request.key in plain) plain[request.key] = request.value === 'true' ? true : request.value === 'false' ? false : request.value
        return { revision: 4, daemon_restart: false }
      }
      if (request.type === 'chat.answering') return { answers_chat: request.on === true }
      return {}
    },
    watch: () => () => {},
  }
  return stub
}

function load(file, stub, extra = {}) {
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': stub } })
  const module = harness.load(path.join(harness.src, file), {
    level: 'admin',
    globals: GLOBALS,
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': stub,
      '../reachable': { useTimesReached: () => 0 },
      './SettingsFields': fields,
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      './Switch': { default: () => null },
      '../fontProbe': { availableFonts: names => names },
      ...extra,
    },
  })
  return { module, fields }
}

const EMPTY_LISTS = { 'platforms.allowed_chat_ids': [], 'platforms.allowed_user_ids': [] }

function cardsOf(tree) {
  return nodes(tree).filter(node => node.props && node.props.role === 'group' && ['Telegram', 'Discord', 'Slack'].includes(node.props['aria-label']))
}

const cases = {
  cards: async () => {
    const answered = { agents: [], multi_agent: false, own_agent: { name: 'Spark' }, answered_by: { telegram: 'Spark', discord: 'Spark', slack: 'Spark' }, platforms: [{ agent: 'Spark', platform: 'telegram', health: 'connected as @spark_bot', own_agent: true }], unanswered: [], whole: true }
    const stub = daemon({ agents: answered, held: { 'platforms.telegram.token': true, 'platforms.slack.token': true }, lists: EMPTY_LISTS })
    const { module } = load('components/SettingsConfigurations.tsx', stub, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } })
    const tree = await mount(module.default, {}).settle()
    const cards = cardsOf(tree)
    assert.deepEqual(cards.map(card => card.props['aria-label']), ['Telegram', 'Discord', 'Slack'], 'the platforms are not drawn one card each')
    const labels = card => nodes(card).filter(node => node.type === 'label').map(textOf)
    assert.deepEqual(labels(cards[0]), ['Telegram bot token'], 'the Telegram card does not hold exactly its own token field')
    assert.deepEqual(labels(cards[1]), ['Discord bot token'], 'the Discord card does not hold exactly its own token field')
    assert.deepEqual(labels(cards[2]), ['Slack bot token', 'Slack app token'], 'the Slack card does not hold exactly its two token fields')
    for (const card of [cards[0], cards[2]]) assert.ok(textOf(card).includes("Answered by Spark (the install's own agent)"), card.props['aria-label'] + ' does not say the own agent the daemon names answers it: ' + textOf(card))
    assert.ok(!textOf(cards[1]).includes('Answered by'), 'a card with no token and no channel says someone answers it: ' + textOf(cards[1]))
    assert.ok(textOf(cards[0]).includes('Spark: connected as @spark_bot'), 'the live state the daemon reports for Telegram is not on its card: ' + textOf(cards[0]))
    assert.ok(textOf(cards[1]).includes('Not set up: no token is stored.'), 'a Discord card with no token does not say it is not set up: ' + textOf(cards[1]))
    assert.ok(textOf(cards[2]).includes('Slack app token is missing'), 'a Slack card with only its bot token does not say the app token is missing: ' + textOf(cards[2]))
    const page = textOf(tree)
    assert.equal(page.split('Allowed chats').length - 1, 1, 'the allowed chats list is not drawn exactly once: ' + page)
    assert.equal(page.split('Allowed people, for groups').length - 1, 1, 'the allowed people list is not drawn exactly once: ' + page)
    assert.ok(page.includes('applies to every platform'), 'the shared lists do not say they apply to every platform')
    for (const card of cards) assert.ok(!textOf(card).includes('Allowed chats'), 'a platform card carries a list every platform shares')
    assert.ok(!page.includes('config.toml'), 'the platforms section still sends the operator to config.toml: ' + page)
    const silent = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS })
    const quiet = await mount(load('components/SettingsConfigurations.tsx', silent, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }).module.default, {}).settle()
    assert.ok(!textOf(quiet).includes('Answered by'), 'the control failed: a card says who answers when the daemon named nobody: ' + textOf(quiet))
    assert.ok(textOf(quiet).includes('Token stored.') === false && textOf(quiet).includes('Not set up: no token is stored.'), 'the control failed: a card with no token says it is set up: ' + textOf(quiet))
    const many = daemon({ agents: { agents: [], multi_agent: true, answered_by: { telegram: 'scout', discord: '', slack: '' }, platforms: [], unanswered: [], whole: true }, held: { 'platforms.telegram.token': true }, lists: EMPTY_LISTS })
    const team = cardsOf(await mount(load('components/SettingsConfigurations.tsx', many, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }).module.default, {}).settle())
    assert.ok(textOf(team[0]).includes('Answered by scout') && !textOf(team[0]).includes('own agent'), 'with multi-agent on the Telegram card does not name the installed agent alone: ' + textOf(team[0]))
    assert.ok(textOf(team[0]).includes('Token stored. The daemon has not reported this connection.'), 'a stored token the daemon reports nothing for is not said: ' + textOf(team[0]))
    assert.ok(!textOf(team[1]).includes('Answered by'), 'with multi-agent on a card nobody answers still names someone: ' + textOf(team[1]))
    console.log('PASS cards: Telegram, Discord and Slack each have one card with their own token fields, their live state and who the daemon says answers them; the two shared lists are drawn once above the cards; no config.toml hint')
  },

  listsave: async () => {
    const stub = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists: { 'platforms.allowed_chat_ids': [], 'platforms.allowed_user_ids': ['7781', '7781'] } })
    const saves = []
    const latest = () => saves.slice(-3)
    const pending = () => latest().some(entry => entry.pending())
    const saveAll = async () => { for (const entry of latest()) await entry.save() }
    const { module, fields } = load('components/SettingsConfigurations.tsx', stub, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) } })
    const page = mount(module.default, {})
    let tree = await page.settle()
    const input = label => nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === label)
    const press = (label) => nodes(tree).find(node => node.type === 'button' && (node.props['aria-label'] === label || textOf(node).trim() === label))
    const addTo = async (list, value) => {
      input('Chat or channel ID to add to ' + list).props.onChange({ target: { value } })
      tree = await page.settle()
      const cards = nodes(tree).filter(node => node.props && node.props.role === 'group' && node.props['aria-labelledby'])
      const own = cards.find(card => textOf(card).startsWith(list))
      nodes(own).find(node => node.type === 'button' && textOf(node).trim() === 'Add').props.onClick()
      tree = await page.settle()
    }
    assert.ok(input('Chat or channel ID to add to Allowed chats') && input('Person ID to add to Allowed people, for groups'), 'the shared lists are not drawn as editable lists')
    assert.equal(pending(), false, 'the control failed: an untouched list counts as a change to save')
    await addTo('Allowed chats', '-100245')
    await addTo('Allowed chats', '-100246')
    assert.ok(textOf(tree).includes('-100245') && textOf(tree).includes('-100246'), 'an added chat is not shown in its list: ' + textOf(tree))
    assert.equal(pending(), true, 'an added chat does not count as a change to save')
    await saveAll()
    const written = stub.sent.filter(request => request.type === 'setting.set_list')
    assert.equal(JSON.stringify(written), JSON.stringify([{ type: 'setting.set_list', key: 'platforms.allowed_chat_ids', values: ['-100245', '-100246'] }]), 'saving the lists did not send the changed list, and only it, with setting.set_list: ' + JSON.stringify(written))
    assert.equal(fields.waitsForRestart('platforms.allowed_chat_ids'), true, 'a list the daemon said waits for a restart was saved and the page was not told')
    tree = await page.settle()
    const removes = () => nodes(tree).filter(node => node.type === 'button' && node.props['aria-label'] === 'Remove 7781 from Allowed people, for groups')
    assert.equal(removes().length, 2, 'a person listed twice in config.toml is not drawn as two rows')
    removes()[0].props.onClick()
    tree = await page.settle()
    assert.equal(removes().length, 1, 'removing one of two equal rows removed both')
    removes()[0].props.onClick()
    tree = await page.settle()
    await saveAll()
    const emptied = stub.sent.filter(request => request.type === 'setting.set_list').slice(1)
    assert.equal(JSON.stringify(emptied), JSON.stringify([{ type: 'setting.set_list', key: 'platforms.allowed_user_ids', values: [] }]), 'removing the last person did not write an empty list: ' + JSON.stringify(emptied))
    tree = await page.settle()
    assert.ok(textOf(tree).includes('group chats are blocked'), 'an emptied people list does not say what the daemon does with groups')
    for (const request of stub.sent.filter(request => request.type === 'setting.set_list')) console.log('SENT ' + JSON.stringify(request))
    console.log('PASS listsave: an added chat and an emptied people list are each saved once with setting.set_list, the unchanged list is not sent, and the restart the daemon asked for reaches the page')
  },

  storedtoken: async () => {
    const stub = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, held: { 'platforms.telegram.token': true }, lists: EMPTY_LISTS })
    const saves = []
    const { module } = load('components/SettingsConfigurations.tsx', stub, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) } })
    const tokenField = (tree, label) => {
      const card = cardsOf(tree).find(one => one.props['aria-label'] === label)
      return nodes(card).find(node => node.type === 'input' && node.props.type === 'password')
    }
    const opened = await mount(module.default, {}).settle()
    const discord = tokenField(opened, 'Discord')
    assert.equal(discord.props.placeholder, 'Bot token from the Discord developer portal', 'the control failed: a token field with nothing stored does not ask for its token: ' + discord.props.placeholder)
    const telegram = tokenField(opened, 'Telegram')
    assert.equal(telegram.props.value, '', 'a stored token is put back into its field, where the page could show it: ' + telegram.props.value)
    assert.ok(/^•+$/.test(telegram.props.placeholder ?? ''), 'a stored Telegram token is drawn as an empty field asking for a token, not as a masked stored one: ' + telegram.props.placeholder)
    assert.ok(textOf(cardsOf(opened)[0]).includes('Stored (blank keeps it).'), 'a stored token does not say blank keeps it: ' + textOf(cardsOf(opened)[0]))
    const typed = mount(module.default, {})
    let tree = await typed.settle()
    tokenField(tree, 'Discord').props.onChange({ target: { value: 'discord-bot-token-value' } })
    tree = await typed.settle()
    for (const entry of saves.slice(-3)) if (entry.pending()) await entry.save()
    tree = await typed.settle()
    assert.ok(/^•+$/.test(tokenField(tree, 'Discord').props.placeholder ?? ''), 'a token saved from the page is not drawn as masked and stored: ' + tokenField(tree, 'Discord').props.placeholder)
    assert.ok(stub.sent.some(request => request.type === 'secret.set' && request.key === 'platforms.discord.token'), 'the control failed: the typed Discord token was not sent')
    assert.equal(tokenField(tree, 'Discord').props.value, '', 'a token saved from the page stays the field value, so the page keeps it and the stored mask never shows: ' + tokenField(tree, 'Discord').props.value)
    console.log('PASS storedtoken: a stored token is drawn masked with its value never put back, a token saved from the page leaves its field empty and masked, and a field with nothing stored still asks for its token')
  },

  listelsewhere: async () => {
    const lists = { 'platforms.allowed_chat_ids': ['-100111'], 'platforms.allowed_user_ids': [] }
    const stub = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists })
    const saves = []
    let reached = 0
    const { module } = load('components/SettingsConfigurations.tsx', stub, {
      '../reachable': { useTimesReached: () => reached },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) },
    })
    const page = mount(module.default, {})
    let tree = await page.settle()
    const input = label => nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === label)
    input('Chat or channel ID to add to Allowed chats').props.onChange({ target: { value: '-100245' } })
    tree = await page.settle()
    nodes(nodes(tree).filter(node => node.props && node.props.role === 'group' && node.props['aria-labelledby']).find(card => textOf(card).startsWith('Allowed chats'))).find(node => node.type === 'button' && textOf(node).trim() === 'Add').props.onClick()
    tree = await page.settle()
    lists['platforms.allowed_chat_ids'] = ['-100999']
    reached = 1
    tree = await page.settle()
    assert.ok(textOf(tree).includes('-100245'), 'the control failed: the chat added on the page is not kept through the reconnect: ' + textOf(tree))
    const saveAll = async () => { let refused = ''; for (const entry of saves.slice(-3)) if (entry.pending()) await entry.save().catch(error => { refused += error.message }); return refused }
    const sentLists = () => stub.sent.filter(request => request.type === 'setting.set_list')
    const refused = await saveAll()
    assert.equal(sentLists().length, 0, 'a list another writer changed while the page edited it was overwritten without a word: ' + JSON.stringify(sentLists()))
    assert.ok(refused.includes('platforms.allowed_chat_ids: changed elsewhere to "-100999". Save again to overwrite, or Cancel to reload.'), 'the refusal does not say the list changed elsewhere and how to go on: ' + refused)
    tree = await page.settle()
    assert.equal((await saveAll()), '', 'the second Save is refused too')
    assert.equal(JSON.stringify(sentLists()), JSON.stringify([{ type: 'setting.set_list', key: 'platforms.allowed_chat_ids', values: ['-100111', '-100245'] }]), 'Save again does not overwrite with the list the page shows: ' + JSON.stringify(sentLists()))
    const quiet = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists: { 'platforms.allowed_chat_ids': ['-100111'], 'platforms.allowed_user_ids': [] } })
    const calm = []
    const { module: still } = load('components/SettingsConfigurations.tsx', quiet, { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { calm.push({ save, pending }); return () => {} } }) } })
    const other = mount(still.default, {})
    tree = await other.settle()
    input('Chat or channel ID to add to Allowed chats').props.onChange({ target: { value: '-100245' } })
    tree = await other.settle()
    nodes(nodes(tree).filter(node => node.props && node.props.role === 'group' && node.props['aria-labelledby']).find(card => textOf(card).startsWith('Allowed chats'))).find(node => node.type === 'button' && textOf(node).trim() === 'Add').props.onClick()
    tree = await other.settle()
    for (const entry of calm.slice(-3)) if (entry.pending()) await entry.save()
    assert.equal(quiet.sent.filter(request => request.type === 'setting.set_list').length, 1, 'the control failed: a list nobody else changed is not saved on the first Save')
    console.log('PASS listelsewhere: a list changed elsewhere while the page edited it is refused once with "changed elsewhere ... Save again to overwrite, or Cancel to reload", and Save again writes the page\'s list; an unchanged list saves at once')
  },

  reconnect: async () => {
    const stub = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists: { 'platforms.allowed_chat_ids': [], 'platforms.allowed_user_ids': ['7781'] } })
    const saves = []
    let reached = 0
    const { module } = load('components/SettingsConfigurations.tsx', stub, {
      '../reachable': { useTimesReached: () => reached },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) },
    })
    const page = mount(module.default, {})
    let tree = await page.settle()
    const input = label => nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === label)
    input('Chat or channel ID to add to Allowed chats').props.onChange({ target: { value: '-100245' } })
    tree = await page.settle()
    const lists = nodes(tree).filter(node => node.props && node.props.role === 'group' && node.props['aria-labelledby'])
    nodes(lists.find(card => textOf(card).startsWith('Allowed chats'))).find(node => node.type === 'button' && textOf(node).trim() === 'Add').props.onClick()
    tree = await page.settle()
    assert.ok(textOf(tree).includes('-100245'), 'the control failed: an added chat is not shown before the reconnect: ' + textOf(tree))
    const after = daemon({ agents: { agents: [], platforms: [], unanswered: [], whole: true }, lists: { 'platforms.allowed_chat_ids': [], 'platforms.allowed_user_ids': ['7781', '7782'] } })
    stub.reply = after.reply
    reached = 1
    tree = await page.settle()
    assert.ok(after.sent.some(request => request.type === 'settings'), 'the control failed: the page did not read the lists again after it reached the daemon again')
    assert.ok(textOf(tree).includes('7782'), 'the control failed: a list nobody edited does not show what the daemon now holds: ' + textOf(tree))
    assert.ok(textOf(tree).includes('-100245'), 'a chat added but not yet saved was blanked when the page reached the daemon again: ' + textOf(tree))
    assert.equal(saves.slice(-3).some(entry => entry.pending()), true, 'a chat added before the reconnect no longer counts as a change to save')
    for (const entry of saves.slice(-3)) if (entry.pending()) await entry.save()
    const written = after.sent.filter(request => request.type === 'setting.set_list')
    assert.equal(JSON.stringify(written), JSON.stringify([{ type: 'setting.set_list', key: 'platforms.allowed_chat_ids', values: ['-100245'] }]), 'saving after the reconnect did not send the chat that was added, and only that list: ' + JSON.stringify(written))
    for (const request of written) console.log('SENT ' + JSON.stringify(request))
    console.log('PASS reconnect: a chat added and not yet saved survives the page reaching the daemon again and is the one list saved; a list nobody edited shows what the daemon now holds')
  },

  ownchat: async () => {
    const own = { name: 'Spark', answers_chat: true, chat_daily_cost_limit: null, chat_monthly_cost_limit: null, chat_spent_today: 0.5, chat_spent_this_month: 3.25, group_chats_read_memory: false }
    const stub = daemon({ agents: { agents: [], multi_agent: false, own_agent: own, answered_by: { telegram: 'Spark', discord: 'Spark', slack: 'Spark' }, platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS })
    const saves = []
    const switchStub = { default: ({ checked, onChange, labelledBy }) => ({ type: 'button', props: { role: 'switch', 'aria-checked': checked, 'aria-labelledby': labelledBy, onClick: () => onChange(!checked) } }) }
    const { module } = load('components/SettingsConfigurations.tsx', stub, { './Switch': switchStub, './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) } })
    const page = mount(module.default, {})
    let tree = await page.settle()
    const card = () => nodes(tree).find(node => node.props && node.props.role === 'group' && node.props['aria-label'] === 'Your agent on chat')
    assert.ok(card(), 'the own agent has no chat card while the daemon says it answers chat')
    const said = () => textOf(card())
    assert.ok(said().startsWith('Spark on chat') && said().includes('answering'), 'the chat card does not name the own agent and its state: ' + said())
    assert.ok(said().includes('Chat has no spending cap.'), 'a chat with no limit set does not say it has no spending cap: ' + said())
    assert.ok(said().includes('Spent on chat: $0.50 today, $3.25 this month.'), 'the chat spend the daemon read is not shown: ' + said())
    assert.ok(said().includes('Private chats you list read your shared memory. Group chats do not.'), 'the card does not say which chats read the shared memory: ' + said())
    const toggle = () => nodes(card()).find(node => node.props && node.props.role === 'switch')
    assert.equal(toggle().props['aria-checked'], true, 'the Answer chat switch does not show what the daemon said')
    toggle().props.onClick()
    tree = await page.settle()
    const answering = stub.sent.filter(request => request.type === 'chat.answering')
    assert.equal(JSON.stringify(answering), JSON.stringify([{ type: 'chat.answering', on: false }]), 'turning Answer chat off does not ask the daemon with chat.answering: ' + JSON.stringify(answering))
    assert.equal(toggle().props['aria-checked'], false, 'the switch does not show the state the daemon answered')
    assert.ok(said().includes('paused'), 'a paused chat is not said: ' + said())
    assert.ok(said().includes('each chat message gets a reply that chat is paused, and none is answered later'), 'turning chat off does not say that each message is told and none is answered later: ' + said())
    const daily = () => nodes(card()).find(node => node.type === 'input' && node.props.type === 'number')
    daily().props.onChange({ target: { value: '0' } })
    tree = await page.settle()
    let refused = ''
    for (const entry of saves.slice(-4)) if (entry.pending()) await entry.save().catch(error => { refused = error.message })
    assert.ok(/more than 0 dollars/.test(refused) && stub.sent.every(request => request.type !== 'setting.set'), 'a chat limit of 0 was sent, or refused without saying why: ' + refused)
    daily().props.onChange({ target: { value: '5' } })
    tree = await page.settle()
    for (const entry of saves.slice(-4)) if (entry.pending()) await entry.save()
    tree = await page.settle()
    assert.ok(!said().includes('no spending cap'), 'the card still says chat has no spending cap after a limit was saved: ' + said())
    const limits = stub.sent.filter(request => request.type === 'setting.set')
    assert.equal(JSON.stringify(limits), JSON.stringify([{ type: 'setting.set', key: 'platforms.chat_daily_cost_limit', value: '5' }]), 'a daily chat limit typed on the card is not saved with setting.set: ' + JSON.stringify(limits))
    for (const request of [...answering, ...limits]) console.log('SENT ' + JSON.stringify(request))
    const capped = daemon({ agents: { agents: [], multi_agent: false, own_agent: { ...own, chat_daily_cost_limit: 5, group_chats_read_memory: true }, platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS })
    const cappedText = textOf(await mount(load('components/SettingsConfigurations.tsx', capped, { './Switch': switchStub, './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }).module.default, {}).settle())
    assert.ok(!cappedText.includes('no spending cap') && cappedText.includes('Group chats read it too.'), 'the control failed: a capped chat says it has no cap, or group memory is not said: ' + cappedText)
    const team = textOf(await mount(load('components/SettingsConfigurations.tsx', daemon({ agents: { agents: [], multi_agent: true, own_agent: own, platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS }), { './Switch': switchStub, './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }).module.default, {}).settle())
    assert.ok(!team.includes('on chat') && !team.includes('Answer chat'), 'with multi-agent on the page still says the own agent answers chat: ' + team)
    assert.ok(team.includes('Multi-agent is on: installed agents answer chat; your agent does not.'), 'with multi-agent on the page does not say who answers chat instead: ' + team)
    const older = textOf(await mount(load('components/SettingsConfigurations.tsx', daemon({ agents: { agents: [], multi_agent: false, own_agent: { name: 'Spark' }, platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS }), { './Switch': switchStub, './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }).module.default, {}).settle())
    assert.ok(!older.includes('on chat') && !older.includes('shared memory'), 'a daemon that sent no own-agent chat state is made to say one: ' + older)
    console.log('PASS ownchat: the own agent has one chat card with Answer chat (chat.answering), its two limits (setting.set), the spend the daemon read, no-cap wording and which chats read the shared memory; nothing is drawn without the daemon\'s fields')
  },

  pairchat: async () => {
    const CODE = 'Qx7_' + 'a'.repeat(20) + '-' + 'b'.repeat(18)
    const SAYS = { telegram: 'Open your private Telegram chat with the link below and tap Start within ten minutes. Keep the link private.', discord: 'Copy the line below and paste it into a private message to your discord bot within ten minutes. Keep the code private.' }
    const clock = { now: Date.UTC(2030, 0, 2, 3, 4, 0) }
    class Clock extends Date { constructor(...given) { super(...(given.length > 0 ? given : [clock.now])) } static now() { return clock.now } }
    const timers = []
    const clipboard = []
    const globals = { ...GLOBALS, Date: Clock, encodeURIComponent, window: { ...GLOBALS.window, setInterval: run => { timers.push(run); return timers.length }, clearInterval: id => { timers[id - 1] = null } }, navigator: { clipboard: { writeText: async line => { clipboard.push(line) } } } }
    const lists = { 'platforms.allowed_chat_ids': ['-100245', 'dm:4411'], 'platforms.allowed_user_ids': [] }
    const reach = { times: 0 }
    const agents = { agents: [], multi_agent: false, own_agent: { name: 'Spark' }, answered_by: { telegram: 'Spark', discord: 'Spark', slack: 'Spark' }, platforms: [{ agent: 'Spark', platform: 'telegram', health: 'connected as @spark_bot' }, { agent: 'Spark', platform: 'discord', health: 'connected as application 4411' }, { agent: 'Spark', platform: 'slack', health: 'down: the app token was refused' }], unanswered: [], whole: true }
    const stub = daemon({ agents, held: { 'platforms.telegram.token': true, 'platforms.discord.token': true, 'platforms.slack.token': true, 'platforms.slack.app_token': true }, lists })
    const answer = stub.reply
    const refuse = {}
    const owners = { telegram: [], discord: [{ conversation: 'dm:4411', sender: '4411', username: 'old_owner', display_name: 'Old Owner' }], slack: [] }
    const pending = { telegram: false, discord: false, slack: false }
    const status = platform => ({ platform, pending: pending[platform], owners: owners[platform].map(owner => ({ ...owner })) })
    stub.reply = async request => {
      if (!String(request.type).startsWith('platform.')) return answer(request)
      stub.sent.push(request)
      if (refuse[request.type + ':' + request.platform]) throw new Error(refuse[request.type + ':' + request.platform])
      if (request.type === 'platform.pair.status') return refuse.statusShapeless ? {} : status(request.platform)
      if (request.type === 'platform.unpair') {
        if (request.reset === true) {
          assert.equal(request.conversation, undefined, 'a reset names a chat: ' + JSON.stringify(request))
          delete refuse['platform.pair.status:' + request.platform]
          lists['platforms.allowed_chat_ids'] = []
        }
        owners[request.platform] = owners[request.platform].filter(owner => request.conversation !== undefined && owner.conversation !== request.conversation)
        return { ...status(request.platform), daemon_restart: true }
      }
      assert.equal(request.type, 'platform.pair', 'the card sent a platform request the contract does not name: ' + JSON.stringify(request))
      pending[request.platform] = true
      if (refuse.shapeless) return { platform: request.platform, code: CODE, url: null, command: null, instruction: SAYS.discord, daemon_restart: true }
      const telegram = request.platform === 'telegram'
      return { platform: request.platform, code: CODE, url: telegram ? `https://t.me/spark_bot?start=${CODE}` : null, command: telegram ? null : `pair ${CODE}`, instruction: SAYS[request.platform], daemon_restart: true }
    }
    const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': stub } })
    const module = harness.load(path.join(harness.src, 'components/SettingsConfigurations.tsx'), {
      level: 'admin',
      globals,
      imports: {
        react, 'react/jsx-runtime': jsx, '../daemon': stub,
        '../reachable': { useTimesReached: () => reach.times },
        './SettingsFields': fields,
        './CouldNotRead': { CouldNotRead: () => null },
        './Reading': { Reading: () => null },
        './Switch': { default: () => null },
        '../fontProbe': { availableFonts: names => names },
        './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) },
      },
    })
    let page = mount(module.default, {})
    let tree = await page.settle()
    const card = label => cardsOf(tree).find(node => node.props['aria-label'] === label)
    const button = (label, named) => nodes(card(label)).find(node => node.type === 'button' && (textOf(node).trim() === named || node.props['aria-label'] === named))
    const press = async (label, named) => { button(label, named).props.onClick(); tree = await page.settle() }
    const tick = async () => { for (const run of timers.slice()) if (run) run(); tree = await page.settle() }
    const pairs = () => stub.sent.filter(request => request.type === 'platform.pair')
    const OLD = 'Trusted: @old_owner (Old Owner), chat dm:4411'

    assert.ok(button('Telegram', 'Connect your own chat') && !button('Telegram', 'Add another chat') && !button('Telegram', 'Unpair all'), 'a connected card with no paired chat does not offer exactly Connect your own chat: ' + textOf(card('Telegram')))
    assert.ok(textOf(card('Telegram')).includes('A paired chat can use the agent on this machine, not only its memory, and approve each of its actions there'), 'the offer does not say a paired chat can use the agent, not only memory: ' + textOf(card('Telegram')))
    assert.ok(textOf(card('Discord')).includes(OLD), 'the card does not say which account the daemon trusts, by username and display name: ' + textOf(card('Discord')))
    assert.ok(button('Discord', 'Unpair @old_owner (Old Owner), chat dm:4411 from Discord'), 'a paired account has no Unpair control of its own: ' + textOf(card('Discord')))
    assert.ok(button('Discord', 'Connect your own chat') && button('Discord', 'Add another chat') && button('Discord', 'Unpair all') && textOf(card('Discord')).includes('A new pairing replaces the paired chat unless you choose Add another chat.'), 'a card with a paired chat does not offer replace and add another, or does not say that pairing replaces: ' + textOf(card('Discord')))
    assert.ok(!button('Slack', 'Connect your own chat') && !textOf(card('Slack')).includes('Trusted'), 'the control failed: a card whose connection is down offers pairing: ' + textOf(card('Slack')))

    await press('Telegram', 'Connect your own chat')
    assert.equal(JSON.stringify(pairs()), JSON.stringify([{ type: 'platform.pair', platform: 'telegram' }]), 'Connect your own chat does not ask the daemon with platform.pair and no add_another: ' + JSON.stringify(pairs()))
    const link = nodes(card('Telegram')).find(node => node.type === 'a')
    assert.ok(link && link.props.href === `https://t.me/spark_bot?start=${CODE}`, 'Telegram does not offer the one-tap link the daemon answered: ' + (link && link.props.href))
    assert.equal(link.props.rel, 'noopener noreferrer', 'the pairing link hands the dashboard to the page it opens')
    assert.ok(textOf(card('Telegram')).includes(SAYS.telegram), 'the Telegram card does not say what the daemon said to do: ' + textOf(card('Telegram')))
    const expiresAt = new Date(clock.now + 10 * 60_000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    assert.ok(textOf(card('Telegram')).includes(`expires at ${expiresAt}, 10 minutes after it was issued`), 'the Telegram card does not say when the code expires: ' + textOf(card('Telegram')))

    await press('Discord', 'Add another chat')
    assert.equal(JSON.stringify(pairs()[1]), JSON.stringify({ type: 'platform.pair', platform: 'discord', add_another: true }), 'Add another chat does not ask the daemon to keep the paired chat: ' + JSON.stringify(pairs()))
    const line = nodes(card('Discord')).find(node => node.type === 'code')
    assert.ok(line && textOf(line) === `pair ${CODE}`, 'Discord does not show the daemon\'s line exactly as it answered it: ' + textOf(card('Discord')))
    assert.ok(textOf(card('Discord')).includes(SAYS.discord) && !nodes(card('Discord')).some(node => node.type === 'a'), 'Discord does not say in the daemon\'s words where the line goes, or offers a link: ' + textOf(card('Discord')))
    await press('Discord', 'Copy the Discord pairing line')
    assert.deepEqual(clipboard, [`pair ${CODE}`], 'Copy does not copy exactly the pairing line')
    assert.ok(textOf(card('Discord')).includes('Copied.'), 'Copy does not say it copied')

    await tick()
    assert.ok(!textOf(card('Discord')).includes('Paired:'), 'the control failed: a card says it paired before the daemon paired anything: ' + textOf(card('Discord')))
    owners.discord.push({ conversation: 'dm:5511', sender: '5511', username: null, display_name: 'Owner Two' })
    pending.discord = false
    lists['platforms.allowed_chat_ids'] = ['-100245', 'dm:4411', 'dm:5511']
    agents.platforms[1] = { ...agents.platforms[1], health: 'down: restarting after the allowed chats changed' }
    reach.times += 1
    await tick()
    assert.ok(textOf(card('Discord')).includes('Paired: Owner Two, chat dm:5511.'), 'the card does not say which account the daemon paired: ' + textOf(card('Discord')))
    assert.ok(!textOf(card('Telegram')).includes('Paired:'), 'a Discord pairing is claimed on the Telegram card: ' + textOf(card('Telegram')))
    assert.ok(nodes(tree).some(node => node.type === 'code' && textOf(node) === 'dm:5511'), 'the Allowed chats list does not show the chat the daemon added: ' + textOf(tree))
    agents.platforms[1] = { ...agents.platforms[1], health: 'connected as application 4411' }
    reach.times += 1
    page = mount(module.default, {})
    tree = await page.settle()
    assert.ok(textOf(card('Discord')).includes('Paired: Owner Two, chat dm:5511.') && textOf(card('Discord')).includes(OLD) && textOf(card('Discord')).includes('Trusted: Owner Two, chat dm:5511'), 'after the settings panel is read again the card forgets the pairing or the accounts the daemon trusts: ' + textOf(card('Discord')))
    assert.ok(nodes(card('Telegram')).some(node => node.type === 'a' && node.props.href === `https://t.me/spark_bot?start=${CODE}`), 'a pairing still waiting is dropped when the settings panel is read again: ' + textOf(card('Telegram')))

    await press('Discord', 'Unpair @old_owner (Old Owner), chat dm:4411 from Discord')
    const unpaired = stub.sent.filter(request => request.type === 'platform.unpair')
    assert.equal(JSON.stringify(unpaired), JSON.stringify([{ type: 'platform.unpair', platform: 'discord', conversation: 'dm:4411' }]), 'Unpair does not name the one chat to remove, or sends a reset: ' + JSON.stringify(unpaired))
    assert.ok(!textOf(card('Discord')).includes(OLD) && textOf(card('Discord')).includes('Trusted: Owner Two, chat dm:5511') && textOf(card('Discord')).includes('Unpaired: @old_owner (Old Owner), chat dm:4411. That chat is no longer trusted and can no longer approve actions as your paired chat.'), 'after Unpair the card does not show what the daemon now trusts, or does not say what was removed: ' + textOf(card('Discord')))
    await press('Discord', 'Connect your own chat')
    assert.equal(JSON.stringify(pairs()[2]), JSON.stringify({ type: 'platform.pair', platform: 'discord' }), 'Connect your own chat on a paired card asks to keep the paired chat instead of replacing it: ' + JSON.stringify(pairs()))

    pending.discord = false
    owners.discord.push({ conversation: 'dm:6611', sender: '6611', username: 'third', display_name: 'Third' })
    await tick()
    assert.ok(textOf(card('Discord')).includes('Paired: @third (Third), chat dm:6611.'), 'the replacing pairing is not said: ' + textOf(card('Discord')))
    await press('Discord', 'Unpair every Discord account')
    const all = stub.sent.filter(request => request.type === 'platform.unpair' && request.platform === 'discord')
    assert.equal(JSON.stringify(all[all.length - 1]), JSON.stringify({ type: 'platform.unpair', platform: 'discord' }), 'Unpair all names a chat or asks for a reset: ' + JSON.stringify(all))
    assert.ok(!textOf(card('Discord')).includes('Trusted:') && textOf(card('Discord')).includes('Every Discord account was unpaired. Those chats are no longer trusted and can no longer approve actions as your paired chats.') && !button('Discord', 'Unpair all'), 'after Unpair all the card still shows a trusted account, or does not say what happened: ' + textOf(card('Discord')))
    await press('Discord', 'Connect your own chat')
    pending.discord = true
    await tick()
    assert.ok(!textOf(card('Discord')).includes('Paired:') && !button('Discord', 'Unpair'), 'the control failed: a waiting card says it paired, or offers Unpair while its code waits: ' + textOf(card('Discord')))
    pending.discord = false
    await tick()
    assert.ok(!textOf(card('Discord')).includes('Paired:') && textOf(card('Discord')).includes('The pairing code is no longer waiting'), 'a code that stopped waiting with no new chat is claimed as a pairing: ' + textOf(card('Discord')))
    clock.now += 10 * 60_000
    await tick()
    assert.ok(textOf(card('Telegram')).includes('The pairing code expired before a private chat sent it back. Ask for a new one.') && button('Telegram', 'Connect your own chat'), 'an expired code is still offered, or its expiry is not said: ' + textOf(card('Telegram')))
    assert.ok(!nodes(card('Telegram')).some(node => node.type === 'a'), 'an expired pairing link is still offered')

    refuse['platform.pair:telegram'] = 'Chat pairing is busy. The operator can retry in Settings.'
    await press('Telegram', 'Connect your own chat')
    const alert = nodes(card('Telegram')).find(node => node.props && node.props.role === 'alert')
    assert.ok(alert && textOf(alert).includes(refuse['platform.pair:telegram']), 'a refused pairing is not shown in the daemon\'s words: ' + textOf(card('Telegram')))
    delete refuse['platform.pair:telegram']
    refuse.shapeless = true
    await press('Telegram', 'Connect your own chat')
    assert.ok(textOf(card('Telegram')).includes('without a usable pairing link or line') && button('Telegram', 'Connect your own chat'), 'an answer with neither a link nor a line is drawn as a pairing: ' + textOf(card('Telegram')))
    delete refuse.shapeless

    const DAMAGED = 'Chat pairing cannot be read: invalid paired owners. Open Settings and unpair all accounts for this platform, then pair again.'
    refuse['platform.pair.status:telegram'] = DAMAGED
    page = mount(module.default, {})
    tree = await page.settle()
    const damaged = textOf(card('Telegram'))
    assert.ok(damaged.includes('Who is paired could not be read: ' + DAMAGED), 'a status the daemon refused is not said in its words: ' + damaged)
    const consequence = 'removes from Allowed chats every private chat that pairing could have added. Group chats and channels stay.'
    assert.ok(damaged.includes(consequence) && damaged.indexOf(consequence) < damaged.indexOf('Reset pairing'), 'the reset does not say before its button exactly what it removes: ' + damaged)
    assert.ok(!button('Telegram', 'Connect your own chat'), 'a card whose pairing record cannot be read still offers pairing: ' + damaged)
    await press('Telegram', 'Reset pairing')
    assert.equal(stub.sent.filter(request => request.type === 'platform.unpair' && request.platform === 'telegram').length, 0, 'the reset was sent without being asked once more')
    assert.ok(textOf(card('Telegram')).includes('Reset Telegram pairing now? This cannot be undone.') && button('Telegram', 'Cancel'), 'the reset does not ask once more before it is sent: ' + textOf(card('Telegram')))
    await press('Telegram', 'Cancel')
    assert.equal(stub.sent.filter(request => request.type === 'platform.unpair' && request.platform === 'telegram').length, 0, 'Cancel sent the reset')
    await press('Telegram', 'Reset pairing')
    await press('Telegram', 'Reset Telegram pairing now')
    const resets = stub.sent.filter(request => request.type === 'platform.unpair' && request.platform === 'telegram')
    assert.equal(JSON.stringify(resets), JSON.stringify([{ type: 'platform.unpair', platform: 'telegram', reset: true }]), 'the reset is not the one explicit reset request: ' + JSON.stringify(resets))
    assert.ok(textOf(card('Telegram')).includes('Pairing for Telegram was reset.') && button('Telegram', 'Connect your own chat'), 'after the reset the card does not say what was removed, or does not offer pairing again: ' + textOf(card('Telegram')))
    refuse['platform.pair.status:telegram'] = 'Chat pairing is busy. The operator can retry in Settings.'
    page = mount(module.default, {})
    tree = await page.settle()
    assert.ok(textOf(card('Telegram')).includes('Chat pairing is busy') && !button('Telegram', 'Reset pairing'), 'the control failed: a status error that is not a damaged record offers the reset: ' + textOf(card('Telegram')))
    delete refuse['platform.pair.status:telegram']
    refuse.statusShapeless = true
    page = mount(module.default, {})
    tree = await page.settle()
    assert.ok(textOf(card('Telegram')).includes('The daemon answered without the paired chats') && !button('Telegram', 'Reset pairing'), 'the control failed: an answer without the paired chats offers the reset that clears every allowed chat: ' + textOf(card('Telegram')))
    delete refuse.statusShapeless

    for (const request of stub.sent.filter(request => String(request.type).startsWith('platform.'))) console.log('SENT ' + JSON.stringify(request))
    console.log('PASS pairchat: a connected card shows the accounts the daemon trusts (platform.pair.status) each with Unpair (platform.unpair); offers Connect your own chat (replaces), Add another chat (add_another) and Unpair all, with one line that pairing replaces; on a damaged record only Reset pairing (reset: true) after one confirmation; Telegram gets the daemon\'s one-tap link, Discord its line verbatim with Copy; each says when the code expires and which account the daemon then paired, survives the panel being read again, and says a refusal in the daemon\'s words; a down card offers nothing')
  },

  ownagent: async () => {
    const scope = { './PageActions': harness.placeholders(path.join(harness.src, 'components/PageActions.tsx'), { PageActionScope: ({ children }) => children }) }
    const shown = async agents => {
      const { module } = load('components/SettingsAgents.tsx', daemon({ agents }), scope)
      return textOf(await mount(module.default, {}).settle())
    }
    const never = { reply: () => new Promise(() => {}), watch: () => () => {} }
    const { module: reading } = load('components/SettingsAgents.tsx', never, scope)
    const unanswered = textOf(await mount(reading.default, {}).settle())
    assert.ok(unanswered.includes('Reading the agents.'), 'the control failed: the Agents tab does not say it is reading before the daemon answers: ' + unanswered)
    assert.ok(!unanswered.includes('default, owns this install') && !unanswered.includes('names it') && !unanswered.includes('multi-agent'), 'the Agents tab says something about the own agent before the daemon has answered: ' + unanswered)
    const alone = await shown({ agents: [{ name: 'minuteman', installed: false }], multi_agent: false, own_agent: { name: 'Spark' } })
    assert.ok(alone.indexOf('Spark (default, owns this install)') >= 0, 'the Agents tab does not show the own agent as default and owner: ' + alone)
    assert.ok(alone.indexOf('Spark (default, owns this install)') < alone.indexOf('Shared memory'), 'the own agent is not shown first: ' + alone)
    assert.ok(!alone.includes('resolute agent install'), 'with multi-agent off the Agents tab still offers to install a second agent: ' + alone)
    assert.ok(!alone.includes('minuteman'), 'with multi-agent off the Agents tab shows an agent that is not installed: ' + alone)
    assert.ok(alone.includes('multi-agent, which is off'), 'with multi-agent off the Agents tab does not say more agents are off: ' + alone)
    const older = await shown({ agents: [] })
    assert.ok(!older.includes('multi-agent') && !older.includes('default, owns this install'), 'a daemon that said nothing about multi-agent or its own agent is made to say it: ' + older)
    assert.ok(older.includes('resolute agent install <path>'), 'a daemon that said nothing about multi-agent loses the install hint it gives today: ' + older)
    const many = await shown({ agents: [], multi_agent: true, own_agent: { name: 'Spark' } })
    assert.ok(many.includes('resolute agent install <path>'), 'the control failed: with multi-agent on the empty Agents tab does not say how to add one: ' + many)
    assert.ok(!many.includes('multi-agent, which is off'), 'with multi-agent on the Agents tab says it is off: ' + many)
    assert.ok(many.includes('Spark (default, owns this install)'), 'with multi-agent on the own agent is no longer shown first: ' + many)
    console.log('PASS ownagent: the own agent is shown first as default and owner; with multi-agent off nothing offers a second agent, and with it on the install hint returns')
  },
  ownerapprovals: async () => {
    const KEY = 'platforms.owner_chat_approvals'
    const LABEL = 'Approve actions in your own chat'
    const switchStub = { default: ({ checked, onChange, labelledBy, disabled }) => ({ type: 'button', props: { role: 'switch', 'aria-checked': checked, 'aria-labelledby': labelledBy, disabled: disabled === true, onClick: () => onChange(!checked) } }) }
    const EVERY = 'platforms.allow_permission_prompts'
    const LOCKED = 'All private chats may approve, so the paired chat does too: platforms.allow_permission_prompts is on in config.toml. Turn that off to let this switch decide.'
    const opened = async (held, heldOn = null) => {
      const stub = daemon({ agents: { agents: [], multi_agent: false, own_agent: { name: 'Spark', answers_chat: true, owner_chat_approvals: held !== false, owner_chat_approvals_held_on: heldOn }, platforms: [], unanswered: [], whole: true }, lists: EMPTY_LISTS, plain: { [KEY]: held } })
      const saves = []
      const { module } = load('components/SettingsConfigurations.tsx', stub, { './Switch': switchStub, './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, pending) => { saves.push({ save, pending }); return () => {} } }) } })
      const page = mount(module.default, {})
      const view = { stub, tree: await page.settle() }
      view.toggle = () => {
        const label = nodes(view.tree).find(node => node.props && typeof node.props.id === 'string' && textOf(node).trim() === LABEL)
        assert.ok(label, 'Settings has no switch named "' + LABEL + '": ' + textOf(view.tree))
        return nodes(view.tree).find(node => node.props && node.props.role === 'switch' && node.props['aria-labelledby'] === label.props.id)
      }
      view.pending = () => saves.some(entry => entry.pending())
      view.save = async () => { for (const entry of saves) if (entry.pending()) await entry.save() }
      view.settle = async () => { view.tree = await page.settle() }
      view.written = () => stub.sent.filter(request => request.type === 'setting.set' && request.key === KEY)
      return view
    }
    const unset = await opened(null)
    assert.ok(unset.stub.sent.some(request => request.type === 'settings' && request.keys.includes(KEY)), 'the page never asks the daemon for ' + KEY)
    assert.ok(unset.toggle(), 'the approvals switch is not a switch tied to its label')
    assert.equal(unset.toggle().props['aria-checked'], true, 'with nothing written the switch does not read on, the default')
    assert.ok(textOf(unset.tree).includes("The agent asks in your paired private chat and you tap to allow each action once. Group chats and other people's chats never get approval questions."), 'the switch does not say what it does in one plain sentence: ' + textOf(unset.tree))
    assert.equal(unset.pending(), false, 'the control failed: an untouched switch counts as a change to save')
    unset.toggle().props.onClick()
    await unset.settle()
    assert.equal(unset.toggle().props['aria-checked'], false, 'the switch does not show it was turned off')
    assert.equal(unset.pending(), true, 'turning the switch off does not count as a change to save')
    await unset.save()
    assert.equal(JSON.stringify(unset.written()), JSON.stringify([{ type: 'setting.set', key: KEY, value: 'false' }]), 'turning approvals off does not write ' + KEY + ' = false: ' + JSON.stringify(unset.written()))
    const off = await opened(false)
    assert.equal(off.toggle().props['aria-checked'], false, 'with the daemon holding false the switch still reads on')
    off.toggle().props.onClick()
    await off.settle()
    await off.save()
    assert.equal(JSON.stringify(off.written()), JSON.stringify([{ type: 'setting.set', key: KEY, value: 'true' }]), 'turning approvals back on does not write ' + KEY + ' = true: ' + JSON.stringify(off.written()))
    const on = await opened(true)
    assert.equal(on.toggle().props['aria-checked'], true, 'with the daemon holding true the switch reads off')
    await on.save()
    assert.equal(on.written().length, 0, 'the control failed: a switch nobody touched wrote its key')
    for (const view of [unset, off, on]) {
      assert.ok(!textOf(view.tree).includes(LOCKED), 'the control failed: with ' + EVERY + ' off the page says every private chat may approve')
      assert.equal(view.toggle().props.disabled, false, 'the control failed: with ' + EVERY + ' off the switch cannot be changed')
    }
    const every = await opened(null, LOCKED.replace(EVERY, '`' + EVERY + '`'))
    assert.equal(every.toggle().props['aria-checked'], true, 'with ' + EVERY + ' on every private chat may approve, yet the switch reads off')
    assert.equal(every.toggle().props.disabled, true, 'with ' + EVERY + ' on the switch can still be changed')
    assert.ok(textOf(every.tree).includes(LOCKED), 'with ' + EVERY + ' on the page does not say why the switch is on: ' + textOf(every.tree))
    every.toggle().props.onClick()
    await every.settle()
    assert.equal(every.toggle().props['aria-checked'], true, 'a press on the locked switch turned it off')
    assert.equal(every.pending(), false, 'a press on the locked switch counts as a change to save')
    await every.save()
    assert.equal(every.written().length, 0, 'the locked switch wrote its key: ' + JSON.stringify(every.written()))
    for (const request of [...unset.written(), ...off.written()]) console.log('SENT ' + JSON.stringify(request))
    console.log('PASS ownerapprovals: Settings has "' + LABEL + '", reads ' + KEY + ' from the daemon (unset reads on), and a toggle saves the key with setting.set false and true; an untouched switch writes nothing; with ' + EVERY + ' on the switch shows on, cannot be changed, writes nothing and says why')
  },
  pairbeforeconnect: async () => {
    GLOBALS.window.setInterval = () => 1
    GLOBALS.window.clearInterval = () => {}
    const draft = { './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: () => () => {} }) } }
    const quiet = { agents: [], multi_agent: false, own_agent: { name: 'Spark' }, answered_by: { telegram: 'Spark', discord: '', slack: '' }, platforms: [], unanswered: [], whole: true }
    const opened = async (held) => {
      const stub = daemon({ agents: quiet, held, lists: EMPTY_LISTS })
      const original = stub.reply
      stub.reply = async request => request.type === 'platform.pair' ? (stub.sent.push(request), { platform: 'telegram', code: 'c', url: 'https://t.me/spark_bot?start=c', command: null, instruction: 'Open your private Telegram chat with the link below and tap Start within ten minutes.', daemon_restart: true }) : original(request)
      const page = mount(load('components/SettingsConfigurations.tsx', stub, draft).module.default, {})
      const view = { stub, page, tree: await page.settle() }
      view.card = name => cardsOf(view.tree).find(card => card.props['aria-label'] === name)
      view.offer = name => nodes(view.card(name)).find(node => node.type === 'button' && textOf(node).trim() === 'Connect your own chat')
      return view
    }
    const stored = await opened({ 'platforms.telegram.token': true })
    assert.ok(textOf(stored.card('Telegram')).includes('Token stored. The daemon has not reported this connection.'), 'the control failed: the Telegram card is not in the token-stored, not-connected state: ' + textOf(stored.card('Telegram')))
    assert.ok(stored.offer('Telegram'), 'a bot with its token stored and no allowed chat does not offer Connect your own chat, and the daemon connects it only while a pairing code waits: ' + textOf(stored.card('Telegram')))
    stored.offer('Telegram').props.onClick()
    stored.tree = await stored.page.settle()
    const asked = stored.stub.sent.filter(request => request.type === 'platform.pair')
    assert.equal(JSON.stringify(asked), JSON.stringify([{ type: 'platform.pair', platform: 'telegram' }]), 'Connect your own chat on a not-yet-connected bot does not ask the daemon for a pairing code: ' + JSON.stringify(asked))
    assert.ok(textOf(stored.card('Telegram')).includes('Open your Telegram chat with the bot'), 'the pairing link is not shown after the press: ' + textOf(stored.card('Telegram')))
    assert.ok(!stored.offer('Discord'), 'the control failed: a card with no token offers pairing')
    const halfSlack = await opened({ 'platforms.slack.token': true })
    assert.ok(!halfSlack.offer('Slack'), 'the control failed: a Slack card missing its app token offers pairing')
    console.log('SENT ' + JSON.stringify(asked[0]))
    console.log('PASS pairbeforeconnect: a bot whose tokens are stored but which the daemon has not connected offers Connect your own chat and asks for a code with platform.pair; a card with no token, or a Slack card missing a token, offers nothing')
  },
}

Promise.resolve().then(() => {
  const name = process.argv[2]
  assert.ok(name in cases, 'name a case: ' + Object.keys(cases).join(', '))
  return cases[name]()
}).catch(error => { console.error(error); process.exitCode = 1 })
