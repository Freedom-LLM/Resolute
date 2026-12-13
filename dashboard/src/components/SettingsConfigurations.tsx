import { PageActionButton, PageActionInput, PageActionScope, PageActionSelect } from './PageActions'
import { CouldNotRead } from './CouldNotRead'
import { reply } from '../daemon'
import { Reading } from './Reading'
import { useTimesReached } from '../reachable'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { useDraft } from './SettingsDraft'
import { hasChanges, hasSecretChanges, inEffect, listChanged, readLists, readRows, readSettings, writeList, writeSecrets, writeSettings } from './SettingsFields'
import type { Held } from './SettingsFields'
import { availableFonts } from '../fontProbe'
import RestartNotice from './RestartNotice'
import { withCodeSpans } from './Markdown'
import Switch from './Switch'

export const FONTS: { label: string; stack: string }[] = [
  { label: 'Arial', stack: 'Arial, "Liberation Sans", "Helvetica Neue", Helvetica, sans-serif' },
  { label: 'Helvetica', stack: '"Helvetica Neue", Helvetica, Arial, "Liberation Sans", sans-serif' },
  { label: 'Verdana', stack: 'Verdana, "DejaVu Sans", Geneva, sans-serif' },
  { label: 'Tahoma', stack: 'Tahoma, "DejaVu Sans", Geneva, Verdana, sans-serif' },
  { label: 'Times New Roman', stack: '"Times New Roman", "Liberation Serif", Times, serif' },
  { label: 'Georgia', stack: 'Georgia, "Liberation Serif", "Times New Roman", serif' },
  { label: 'Courier New', stack: '"Courier New", "Liberation Mono", Courier, monospace' },
]

export const SIZES: { label: string; px: number }[] = [
  { label: 'Small', px: 14 },
  { label: 'Medium', px: 16 },
  { label: 'Large', px: 18 },
  { label: 'Extra large', px: 20 },
]

const KEYS = ['display.chat_font', 'display.chat_size']

const PLAIN_EMAIL_KEYS = ['operator.email']

const KEPT = 'Stored (blank keeps it).'

const KEPT_MASKED = '\u2022'.repeat(12)

function Field({
  label,
  value,
  onChange,
  placeholder,
  type = 'text',
  small = false,
  hint,
  setting,
  autoComplete = 'off',
}: {
  label: string
  value: string
  onChange: (next: string) => void
  placeholder?: string
  type?: string
  small?: boolean
  hint?: string
  setting?: string
  autoComplete?: string
}) {
  const id = useId()
  const hintId = useId()
  return (
    <PageActionScope needed="admin"><>
      <div className="row">
        <label className="row__label" htmlFor={id}>
          {label}
        </label>
        <PageActionInput
          id={id}
          type={type}
          className={small ? 'field field--sm' : 'field'}
          placeholder={placeholder}
          spellCheck={false}
          autoComplete={autoComplete}
          aria-describedby={hint ? hintId : undefined}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
      </div>
      {setting === undefined ? null : <RestartNotice setting={setting} />}
      {hint ? (
        <p className="hint" id={hintId}>
          {hint}
        </p>
      ) : null}
    </></PageActionScope>
  )
}

function EmailSetting() {
  const { markDirty, register } = useDraft()
  const [held, setHeld] = useState<Held>({})
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')
  const asRead = useRef<Held>({})

  const at = (key: string) => held[key] ?? ''
  const put = (key: string, next: string) => {
    setHeld((current) => ({ ...current, [key]: next }))
    markDirty()
  }

  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readRows(PLAIN_EMAIL_KEYS)
      .then((rows) => {
        if (dropped) return
        const plain: Held = {}
        for (const [key, row] of Object.entries(rows)) plain[key] = row.value
        asRead.current = plain
        setHeld(plain)
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const save = useCallback(async () => {
    const plain: Held = {}
    for (const key of PLAIN_EMAIL_KEYS) plain[key] = held[key] ?? ''
    await writeSettings(plain, asRead.current)
    setHeld(plain)
  }, [held])

  useEffect(() => {
    if (!loaded) return
    return register(save, () =>
      hasChanges(Object.fromEntries(PLAIN_EMAIL_KEYS.map((key) => [key, held[key] ?? ''])), asRead.current))
  }, [register, save, loaded])

  if (!loaded && couldNotRead.length === 0) {
    return (
      <PageActionScope needed="admin"><>
        <h4 className="fields__heading">Email</h4>
        <Reading what="the email settings" />
      </></PageActionScope>
    )
  }

  return (
    <PageActionScope needed="admin"><>
      <h4 className="fields__heading">Email</h4>

      <CouldNotRead why={couldNotRead} />

      <Field
        label="Email address"
        type="email"
        placeholder="you@example.com"
        value={at('operator.email')}
        onChange={(next) => put('operator.email', next)}
        setting="operator.email"
        hint="Shared with the agent. Resolute has no email agent: no mail is sent or read."
      />
    </></PageActionScope>
  )
}

type Platform = { key: string; label: string; tokens: { key: string; label: string; placeholder: string; needs?: string }[] }

export const PLATFORMS: Platform[] = [
  { key: 'telegram', label: 'Telegram', tokens: [{ key: 'platforms.telegram.token', label: 'Telegram bot token', placeholder: 'Bot token from BotFather' }] },
  { key: 'discord', label: 'Discord', tokens: [{ key: 'platforms.discord.token', label: 'Discord bot token', placeholder: 'Bot token from the Discord developer portal' }] },
  {
    key: 'slack',
    label: 'Slack',
    tokens: [
      { key: 'platforms.slack.token', label: 'Slack bot token', placeholder: 'Bot user OAuth token' },
      { key: 'platforms.slack.app_token', label: 'Slack app token', placeholder: 'App-level token', needs: 'Required with the bot token (socket mode).' },
    ],
  },
]

const PLATFORM_TOKEN_KEYS = PLATFORMS.flatMap((platform) => platform.tokens.map((token) => token.key))

export const SHARED_LISTS: { key: string; label: string; adds: string; says: string; empty: string }[] = [
  {
    key: 'platforms.allowed_chat_ids',
    label: 'Allowed chats',
    adds: 'Chat or channel ID',
    says: 'The chats and channels a bot may answer.',
    empty: 'No chat is listed, so the daemon does not connect the bot until you pair your own chat. Press Connect your own chat on the bot card below, or add a chat or channel ID.',
  },
  {
    key: 'platforms.allowed_user_ids',
    label: 'Allowed people, for groups',
    adds: 'Person ID',
    says: 'The people a bot answers in a group chat. A listed private chat always answers its own person.',
    empty: 'No person is listed, so group chats are blocked. Listed private chats still answer.',
  },
]

const LIST_KEYS = SHARED_LISTS.map((list) => list.key)

type Channel = { agent: string; platform: string; health: string }

export function hasAnAnswerer(platform: Platform, stored: Record<string, boolean>, channels: Channel[]): boolean {
  return channels.some((channel) => channel.platform === platform.key) || platform.tokens.some((token) => stored[token.key])
}

export function liveState(platform: Platform, stored: Record<string, boolean>, channels: Channel[]): string[] {
  const here = channels.filter((channel) => channel.platform === platform.key)
  if (here.length > 0) return here.map((channel) => `${channel.agent}: ${channel.health}`)
  const held = platform.tokens.filter((token) => stored[token.key])
  if (held.length === 0) return ['Not set up: no token is stored.']
  if (held.length < platform.tokens.length) return ['Not connected: ' + platform.tokens.filter((token) => !stored[token.key]).map((token) => token.label).join(', ') + ' is missing.']
  return ['Token stored. The daemon has not reported this connection.']
}

export const PAIRING_LASTS_MINUTES = 10

const LOOK_FOR_THE_PAIRED_CHAT_MS = 2000

export const PAIRING_EXPIRED = 'The pairing code expired before a private chat sent it back. Ask for a new one.'
export const CODE_NO_LONGER_WAITING = 'The pairing code is no longer waiting: it was used, voided or expired. Check the trusted chats above, and ask for a new one if your chat is not there.'

export const OWN_CHAT_OFFER = 'Pair your own private chat with this bot. A paired chat can use the agent on this machine, not only its memory, and approve each of its actions there, so pair only an account that is yours.'

export const PAIRING_REPLACES = 'A new pairing replaces the paired chat unless you choose Add another chat.'

export const RESET_REMOVES = 'Resetting moves the damaged pairing record aside and removes from Allowed chats every private chat that pairing could have added. Group chats and channels stay. Review Allowed chats afterward, then pair again.'

export const RECORD_DAMAGED = 'Chat pairing cannot be read'

export function connectedTo(platform: Platform, channels: Channel[]): Channel | undefined {
  return channels.find((channel) => channel.platform === platform.key && channel.health.startsWith('connected as '))
}

type PairingAnswer = { instruction: string; url: string | null; command: string | null }

export function pairingOf(data: unknown): PairingAnswer {
  const held = (data ?? {}) as Record<string, unknown>
  const text = (value: unknown) => (typeof value === 'string' && value.length > 0 ? value : null)
  const url = text(held.url)
  const command = text(held.command)
  const instruction = text(held.instruction)
  if (instruction === null || (url === null) === (command === null) || (url !== null && !url.startsWith('https://t.me/'))) {
    throw new Error('The daemon answered without a usable pairing link or line. Ask for a new one.')
  }
  return { instruction, url, command }
}

type Owner = { conversation: string; username: string; displayName: string }

type PairStatus = { pending: boolean | null; owners: Owner[] }

export function pairStatusOf(data: unknown): PairStatus {
  const held = (data ?? {}) as Record<string, unknown>
  if (!Array.isArray(held.owners)) throw new Error('The daemon answered without the paired chats. Reload the page to ask again.')
  const text = (value: unknown) => (typeof value === 'string' ? value.trim() : '')
  const owners = held.owners
    .map((raw) => (raw ?? {}) as Record<string, unknown>)
    .map((row) => ({ conversation: text(row.conversation), username: text(row.username), displayName: text(row.display_name) }))
    .filter((row) => row.conversation.length > 0)
  return { pending: typeof held.pending === 'boolean' ? held.pending : null, owners }
}

export function ownerSays(owner: Owner): string {
  const handle = owner.username.length > 0 ? (owner.username.startsWith('@') ? owner.username : `@${owner.username}`) : ''
  const shown = owner.displayName.length > 0 ? (handle.length > 0 ? `(${owner.displayName})` : owner.displayName) : ''
  const named = [handle, shown].filter((part) => part.length > 0).join(' ')
  return named.length > 0 ? `${named}, chat ${owner.conversation}` : `chat ${owner.conversation}`
}

function clockOf(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
}

type Pairing = PairingAnswer & { expires: number; before: string[] }

type PairingHeld = { pairing: Pairing | null; said: string; refused: string }

const PAIRINGS_THIS_PAGE = new Map<string, PairingHeld>()

function ConnectOwnChat({ platform, connected, ready, onPaired }: { platform: Platform; connected: boolean; ready: boolean; onPaired: () => void }) {
  const [pairing, setPairing] = useState<Pairing | null>(() => {
    const kept = PAIRINGS_THIS_PAGE.get(platform.key)?.pairing ?? null
    return kept !== null && kept.expires > Date.now() ? kept : null
  })
  const [refused, setRefused] = useState(() => PAIRINGS_THIS_PAGE.get(platform.key)?.refused ?? '')
  const [said, setSaid] = useState(() => PAIRINGS_THIS_PAGE.get(platform.key)?.said ?? '')
  const [owners, setOwners] = useState<Owner[] | null>(null)
  const [unreadable, setUnreadable] = useState('')
  const [confirming, setConfirming] = useState(false)
  const [copied, setCopied] = useState('')
  const [asking, setAsking] = useState(false)
  const reached = useTimesReached()

  const readStatus = async () => pairStatusOf(await reply({ type: 'platform.pair.status', platform: platform.key }))

  const readAgain = async () => {
    setAsking(true)
    try {
      setOwners((await readStatus()).owners)
      setUnreadable('')
    } catch (err) {
      setUnreadable(err instanceof Error ? err.message : String(err))
    } finally {
      setAsking(false)
    }
  }

  useEffect(() => {
    if (!connected) return
    let dropped = false
    reply({ type: 'platform.pair.status', platform: platform.key })
      .then((data) => {
        if (dropped) return
        try {
          setOwners(pairStatusOf(data).owners)
          setUnreadable('')
        } catch (err) {
          setUnreadable(err instanceof Error ? err.message : String(err))
        }
      })
      .catch((err: unknown) => {
        if (!dropped) setUnreadable(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [connected, platform.key, reached])

  const ask = async (addAnother: boolean) => {
    setAsking(true)
    setRefused('')
    setSaid('')
    setCopied('')
    try {
      const before = (owners ?? []).map((owner) => owner.conversation)
      const asked = addAnother ? { type: 'platform.pair', platform: platform.key, add_another: true } : { type: 'platform.pair', platform: platform.key }
      const answer = pairingOf(await reply(asked))
      setPairing({ ...answer, expires: Date.now() + PAIRING_LASTS_MINUTES * 60_000, before })
    } catch (err) {
      setPairing(null)
      setRefused(err instanceof Error ? err.message : String(err))
    } finally {
      setAsking(false)
    }
  }

  const unpair = async (owner: Owner) => {
    setAsking(true)
    setRefused('')
    setSaid('')
    try {
      const status = pairStatusOf(await reply({ type: 'platform.unpair', platform: platform.key, conversation: owner.conversation }))
      setOwners(status.owners)
      setPairing(null)
      setSaid(`Unpaired: ${ownerSays(owner)}. That chat is no longer trusted and can no longer approve actions as your paired chat.`)
      onPaired()
    } catch (err) {
      setRefused(err instanceof Error ? err.message : String(err))
    } finally {
      setAsking(false)
    }
  }

  const unpairAll = async () => {
    setAsking(true)
    setRefused('')
    setSaid('')
    try {
      const status = pairStatusOf(await reply({ type: 'platform.unpair', platform: platform.key }))
      setOwners(status.owners)
      setPairing(null)
      setSaid(`Every ${platform.label} account was unpaired. Those chats are no longer trusted and can no longer approve actions as your paired chats.`)
      onPaired()
    } catch (err) {
      setRefused(err instanceof Error ? err.message : String(err))
    } finally {
      setAsking(false)
    }
  }

  const reset = async () => {
    setConfirming(false)
    setAsking(true)
    setRefused('')
    setSaid('')
    try {
      const status = pairStatusOf(await reply({ type: 'platform.unpair', platform: platform.key, reset: true }))
      setOwners(status.owners)
      setUnreadable('')
      setPairing(null)
      setSaid(`Pairing for ${platform.label} was reset. The private chats pairing could have added were removed from Allowed chats; review them before you pair again.`)
      onPaired()
    } catch (err) {
      setRefused(err instanceof Error ? err.message : String(err))
    } finally {
      setAsking(false)
    }
  }

  useEffect(() => {
    PAIRINGS_THIS_PAGE.set(platform.key, { pairing, said, refused })
  }, [platform.key, pairing, said, refused])

  useEffect(() => {
    if (pairing === null) return
    let dropped = false
    const look = () => {
      if (Date.now() >= pairing.expires) {
        setPairing(null)
        setRefused(PAIRING_EXPIRED)
        return
      }
      readStatus()
        .then((status) => {
          if (dropped) return
          const added = status.owners.filter((owner) => !pairing.before.includes(owner.conversation))
          if (added.length === 0 && status.pending !== false) return
          setPairing(null)
          setOwners(status.owners)
          if (added.length > 0) {
            setSaid(`Paired: ${added.map(ownerSays).join('; ')}.`)
          } else {
            setSaid(CODE_NO_LONGER_WAITING)
          }
          onPaired()
        })
        .catch(() => undefined)
    }
    const timer = window.setInterval(look, LOOK_FOR_THE_PAIRED_CHAT_MS)
    return () => {
      dropped = true
      window.clearInterval(timer)
    }
  }, [pairing, onPaired])

  const copy = (line: string) => {
    const done = navigator.clipboard?.writeText(line)
    if (done === undefined) {
      setCopied('This browser cannot copy here. Select the line and copy it.')
      return
    }
    done.then(() => setCopied('Copied.'), () => setCopied('This browser cannot copy here. Select the line and copy it.'))
  }

  if (!connected && !ready && pairing === null && said.length === 0 && refused.length === 0) return null

  const expires = pairing === null ? '' : `The code expires at ${clockOf(pairing.expires)}, ${PAIRING_LASTS_MINUTES} minutes after it was issued.`
  const paired = connected ? owners ?? [] : []

  if (connected && unreadable.length > 0) {
    const damaged = unreadable.startsWith(RECORD_DAMAGED)
    return (
      <div>
        <p className="hint" role="alert">Who is paired could not be read: {withCodeSpans(unreadable)}</p>
        {damaged ? (
          <>
            <p className="hint">{RESET_REMOVES}</p>
            {confirming ? (
              <div className="row">
                <span className="hint">Reset {platform.label} pairing now? This cannot be undone.</span>
                <PageActionButton type="button" className="btn" aria-label={`Reset ${platform.label} pairing now`} disabled={asking} onClick={reset}>
                  Reset pairing
                </PageActionButton>
                <PageActionButton type="button" className="btn btn--link" disabled={asking} onClick={() => setConfirming(false)}>
                  Cancel
                </PageActionButton>
              </div>
            ) : (
              <PageActionButton type="button" className="btn" disabled={asking} onClick={() => setConfirming(true)}>
                Reset pairing
              </PageActionButton>
            )}
          </>
        ) : (
          <PageActionButton type="button" className="btn" disabled={asking} onClick={readAgain}>
            Read again
          </PageActionButton>
        )}
        {said.length > 0 ? <p className="hint" role="status">{said}</p> : null}
        {refused.length > 0 ? <p className="hint" role="alert">{withCodeSpans(refused)}</p> : null}
      </div>
    )
  }

  return (
    <div>
      {paired.map((owner) => (
        <div className="row" key={owner.conversation}>
          <span className="hint">Trusted: {ownerSays(owner)}</span>
          {pairing === null ? (
            <PageActionButton type="button" className="btn btn--link" aria-label={`Unpair ${ownerSays(owner)} from ${platform.label}`} disabled={asking} onClick={() => unpair(owner)}>
              Unpair
            </PageActionButton>
          ) : null}
        </div>
      ))}
      {pairing === null ? (connected && owners === null ? (
        <p className="hint">Who is paired is not known yet.</p>
      ) : connected || ready ? (
        <>
          <p className="hint">{OWN_CHAT_OFFER}</p>
          {paired.length === 0 ? (
            <PageActionButton type="button" className="btn" disabled={asking} onClick={() => ask(false)}>
              Connect your own chat
            </PageActionButton>
          ) : (
            <>
              <p className="hint">{PAIRING_REPLACES}</p>
              <div className="row">
                <PageActionButton type="button" className="btn" disabled={asking} onClick={() => ask(false)}>
                  Connect your own chat
                </PageActionButton>
                <PageActionButton type="button" className="btn" disabled={asking} onClick={() => ask(true)}>
                  Add another chat
                </PageActionButton>
                <PageActionButton type="button" className="btn btn--link" aria-label={`Unpair every ${platform.label} account`} disabled={asking} onClick={unpairAll}>
                  Unpair all
                </PageActionButton>
              </div>
            </>
          )}
        </>
      ) : null) : (
        <>
          <p className="hint">{pairing.instruction}</p>
          {pairing.url !== null ? (
            <p className="hint">
              <a href={pairing.url} target="_blank" rel="noopener noreferrer">Open your {platform.label} chat with the bot</a>
            </p>
          ) : (
            <div className="row">
              <code className="platformList__value">{pairing.command}</code>
              <PageActionButton type="button" className="btn btn--link" aria-label={`Copy the ${platform.label} pairing line`} onClick={() => copy(pairing.command ?? '')}>
                Copy
              </PageActionButton>
            </div>
          )}
          {copied.length > 0 ? <p className="hint">{copied}</p> : null}
          <p className="hint" role="status">{expires} Waiting for your private chat.</p>
        </>
      )}
      {said.length > 0 ? <p className="hint" role="status">{said}</p> : null}
      {refused.length > 0 ? <p className="hint" role="alert">{withCodeSpans(refused)}</p> : null}
    </div>
  )
}

export function answeredBy(data: unknown, platform: string): string {
  const named = (data as { answered_by?: unknown } | null)?.answered_by
  if (named === null || typeof named !== 'object') return ''
  const who = (named as Record<string, unknown>)[platform]
  return typeof who === 'string' ? who.trim() : ''
}

export const OWN_AGENT_ANSWERS = "(the install's own agent)"

export function answeredBySays(who: string, data: unknown): string {
  const ownAnswers = (data as { multi_agent?: unknown } | null)?.multi_agent === false
  return ownAnswers ? `Answered by ${who} ${OWN_AGENT_ANSWERS}` : `Answered by ${who}`
}

type OwnChat = { name: string; answersChat: boolean; daily: number | null; monthly: number | null; spentToday: number; spentThisMonth: number; groupsRead: boolean }

export const NO_SPENDING_CAP = 'Chat has no spending cap.'

export const PRIVATE_CHATS_READ_MEMORY = 'Private chats you list read your shared memory.'

const DAILY_LIMIT = 'platforms.chat_daily_cost_limit'

const MONTHLY_LIMIT = 'platforms.chat_monthly_cost_limit'

export const MULTI_AGENT_ANSWERS_CHAT = 'Multi-agent is on: installed agents answer chat; your agent does not.'

export const A_LIMIT_ABOVE_NOTHING = 'A chat limit must be more than 0 dollars. Clear the field for no cap, or turn Answer chat off to stop chat.'

export function ownChatOf(data: unknown): OwnChat | null {
  if ((data as { multi_agent?: unknown } | null)?.multi_agent !== false) return null
  const own = (data as { own_agent?: unknown } | null)?.own_agent
  if (own === null || typeof own !== 'object') return null
  const held = own as Record<string, unknown>
  if (typeof held.answers_chat !== 'boolean') return null
  const money = (value: unknown) => (typeof value === 'number' && Number.isFinite(value) ? value : null)
  return {
    name: typeof held.name === 'string' ? held.name.trim() : '',
    answersChat: held.answers_chat,
    daily: money(held.chat_daily_cost_limit),
    monthly: money(held.chat_monthly_cost_limit),
    spentToday: money(held.chat_spent_today) ?? 0,
    spentThisMonth: money(held.chat_spent_this_month) ?? 0,
    groupsRead: held.group_chats_read_memory === true,
  }
}

export function inDollars(amount: number): string {
  return `$${amount.toFixed(2)}`
}

export function spendSays(own: OwnChat, capped: boolean): string[] {
  const spent = `Spent on chat: ${inDollars(own.spentToday)} today, ${inDollars(own.spentThisMonth)} this month.`
  return capped ? [spent] : [NO_SPENDING_CAP, spent]
}

export function limitRefused(limits: Held): string | null {
  const given = Object.values(limits).map((value) => value.trim()).filter((value) => value.length > 0)
  return given.some((value) => !(Number(value) > 0)) ? A_LIMIT_ABOVE_NOTHING : null
}

function OwnAgentChat({ own }: { own: OwnChat }) {
  const { markDirty, register } = useDraft()
  const switchId = useId()
  const limitsAsRead = useRef<Held>({})
  const [limits, setLimits] = useState<Held>({})
  const [answers, setAnswers] = useState(own.answersChat)
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState<{ text: string; refused: boolean }>({ text: '', refused: false })

  useEffect(() => {
    setAnswers(own.answersChat)
  }, [own.answersChat])

  useEffect(() => {
    const read: Held = { [DAILY_LIMIT]: own.daily === null ? '' : String(own.daily), [MONTHLY_LIMIT]: own.monthly === null ? '' : String(own.monthly) }
    limitsAsRead.current = read
    setLimits(read)
  }, [own.daily, own.monthly])

  const [saved, setSaved] = useState(0)

  const save = useCallback(async () => {
    const refused = limitRefused(limits)
    if (refused !== null) throw new Error(refused)
    try {
      await writeSettings(limits, limitsAsRead.current)
    } finally {
      setSaved((count) => count + 1)
    }
  }, [limits])

  const capped = saved >= 0 && Object.values(limitsAsRead.current).some((value) => value.trim().length > 0)

  useEffect(() => register(save, () => hasChanges(limits, limitsAsRead.current)), [register, save])

  const put = (key: string, next: string) => {
    setLimits((current) => ({ ...current, [key]: next }))
    markDirty()
  }

  function turn(on: boolean) {
    setBusy(true)
    setSaid({ text: '', refused: false })
    reply({ type: 'chat.answering', on })
      .then((data) => {
        const now = (data as { answers_chat?: unknown } | null)?.answers_chat === true
        setAnswers(now)
        setSaid({ text: now ? 'Chat answering is on.' : 'Chat answering is paused: each chat message gets a reply that chat is paused, and none is answered later.', refused: false })
      })
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setBusy(false))
  }

  return (
    <PageActionScope needed="admin"><div className="prov" role="group" aria-label="Your agent on chat">
      <div className="prov__head">
        <span className="prov__name">{own.name.length > 0 ? own.name : 'Your agent'} on chat</span>
        <span className="prov__state">{answers ? 'answering' : 'paused'}</span>
      </div>
      <div className="prov__body">
        <div className="row">
          <span className="row__label" id={switchId}>Answer chat</span>
          <Switch needed="admin" checked={answers} labelledBy={switchId} onChange={(next) => (busy ? undefined : turn(next))} />
        </div>
        {said.text.length > 0 ? <p className="hint" role={said.refused ? 'alert' : 'status'}>{said.text}</p> : null}
        <p className="hint">{PRIVATE_CHATS_READ_MEMORY} {own.groupsRead ? 'Group chats read it too.' : 'Group chats do not.'}</p>
        <Field
          label="Daily chat limit (dollars)"
          type="number"
          small
          placeholder="No cap"
          value={limits[DAILY_LIMIT] ?? ''}
          onChange={(next) => put(DAILY_LIMIT, next)}
          setting={DAILY_LIMIT}
        />
        <Field
          label="Monthly chat limit (dollars)"
          type="number"
          small
          placeholder="No cap"
          value={limits[MONTHLY_LIMIT] ?? ''}
          onChange={(next) => put(MONTHLY_LIMIT, next)}
          setting={MONTHLY_LIMIT}
        />
        {spendSays(own, capped).map((line) => (
          <p key={line} className="hint">{line}</p>
        ))}
      </div>
    </div></PageActionScope>
  )
}

function SharedList({ list, entries, onChange }: { list: (typeof SHARED_LISTS)[number]; entries: string[]; onChange: (next: string[]) => void }) {
  const headId = useId()
  const [adding, setAdding] = useState('')
  const add = () => {
    const value = adding.trim()
    if (value.length === 0 || entries.includes(value)) return
    onChange([...entries, value])
    setAdding('')
  }
  return (
    <PageActionScope needed="admin"><div className="platformList" role="group" aria-labelledby={headId}>
      <span className="prov__name" id={headId}>{list.label}</span>
      <p className="hint">{list.says}</p>
      {entries.length === 0 ? <p className="hint">{list.empty}</p> : null}
      {entries.map((value, at) => (
        <div className="row" key={`${at} ${value}`}>
          <code className="platformList__value">{value}</code>
          <PageActionButton type="button" className="btn btn--link" aria-label={`Remove ${value} from ${list.label}`} onClick={() => onChange(entries.filter((_, held) => held !== at))}>
            Remove
          </PageActionButton>
        </div>
      ))}
      <div className="row">
        <PageActionInput
          type="text"
          className="field"
          spellCheck={false}
          autoComplete="off"
          aria-label={`${list.adds} to add to ${list.label}`}
          placeholder={list.adds}
          value={adding}
          onChange={(event) => setAdding(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              add()
            }
          }}
        />
        <PageActionButton type="button" className="btn" disabled={adding.trim().length === 0} onClick={add}>
          Add
        </PageActionButton>
      </div>
      <RestartNotice setting={list.key} />
    </div></PageActionScope>
  )
}

export const OWNER_CHAT_APPROVALS = 'platforms.owner_chat_approvals'

export const OWNER_CHAT_APPROVALS_SAYS = 'The agent asks in your paired private chat and you tap to allow each action once. Group chats and other people\'s chats never get approval questions.'

export function approvalsHeldOnOf(data: unknown): string | null {
  const own = (data as { own_agent?: unknown } | null)?.own_agent
  if (own === null || typeof own !== 'object') return null
  const why = (own as { owner_chat_approvals_held_on?: unknown }).owner_chat_approvals_held_on
  return typeof why === 'string' && why.trim().length > 0 ? why : null
}

function OwnerChatApprovals({ heldOn }: { heldOn: string | null }) {
  const { markDirty, register } = useDraft()
  const switchId = useId()
  const asRead = useRef<Held>({})
  const [on, setOn] = useState(true)
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')
  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readSettings([OWNER_CHAT_APPROVALS])
      .then((held) => {
        if (dropped) return
        asRead.current = inEffect(held, { [OWNER_CHAT_APPROVALS]: 'true' })
        setOn(asRead.current[OWNER_CHAT_APPROVALS] !== 'false')
        setCouldNotRead('')
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const held = heldOn !== null
  const wanted = useCallback((): Held => (held ? asRead.current : { [OWNER_CHAT_APPROVALS]: on ? 'true' : 'false' }), [on, held])

  const save = useCallback(() => writeSettings(wanted(), asRead.current), [wanted])

  useEffect(() => {
    if (!loaded) return
    return register(save, () => hasChanges(wanted(), asRead.current))
  }, [register, save, loaded, wanted])

  return (
    <div>
      <CouldNotRead why={couldNotRead} />
      {!loaded && couldNotRead.length === 0 ? <Reading what="whether your own chat asks for approval" /> : null}
      {loaded ? (
        <>
          <div className="row">
            <span className="row__label" id={switchId}>Approve actions in your own chat</span>
            <Switch
              needed="admin"
              checked={on || held}
              disabled={held}
              labelledBy={switchId}
              onChange={(next) => {
                setOn(next)
                markDirty()
              }}
            />
          </div>
          <p className="hint">{OWNER_CHAT_APPROVALS_SAYS}</p>
          {heldOn !== null ? <p className="hint" role="status">{withCodeSpans(heldOn)}</p> : null}
          <RestartNotice setting={OWNER_CHAT_APPROVALS} />
        </>
      ) : null}
    </div>
  )
}

function PlatformsSetting() {
  const { markDirty, register } = useDraft()
  const [held, setHeld] = useState<Held>({})
  const secretsAsSent = useRef<Held>({})
  const [stored, setStored] = useState<Record<string, boolean>>({})
  const [failed, setFailed] = useState('')
  const [read, setRead] = useState(false)
  const [lists, setLists] = useState<Record<string, string[]>>({})
  const listsAsRead = useRef<Record<string, string[]>>({})
  const [listsFailed, setListsFailed] = useState('')
  const [listsRead, setListsRead] = useState(false)
  const [paired, setPaired] = useState(0)
  const heardAPairing = useCallback(() => setPaired((count) => count + 1), [])

  const at = (key: string) => held[key] ?? ''
  const put = (key: string, next: string) => {
    setHeld((current) => ({ ...current, [key]: next }))
    markDirty()
  }
  const putList = (key: string, next: string[]) => {
    setLists((current) => ({ ...current, [key]: next }))
    markDirty()
  }

  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readRows(PLATFORM_TOKEN_KEYS)
      .then((rows) => {
        if (dropped) return
        const kept: Record<string, boolean> = {}
        for (const [key, row] of Object.entries(rows)) kept[key] = row.held
        setStored(kept)
        setRead(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setFailed(err instanceof Error ? err.message : String(err))
      })
    readLists(LIST_KEYS)
      .then((found) => {
        if (dropped) return
        const was = listsAsRead.current
        const edited = (shown: Record<string, string[]>, key: string) => key in was && listChanged(shown[key] ?? [], was[key] ?? [])
        setLists((shown) => {
          listsAsRead.current = Object.fromEntries(LIST_KEYS.map((key) => [key, edited(shown, key) ? was[key] ?? [] : found[key] ?? []]))
          return Object.fromEntries(LIST_KEYS.map((key) => [key, edited(shown, key) ? shown[key] ?? [] : found[key] ?? []]))
        })
        setListsFailed('')
        setListsRead(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setListsFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, paired])

  const listsToWrite = () => LIST_KEYS.filter((key) => listChanged(lists[key] ?? [], listsAsRead.current[key] ?? []))

  const save = useCallback(async () => {
    const secrets: Held = {}
    for (const key of PLATFORM_TOKEN_KEYS) secrets[key] = held[key] ?? ''
    const refused: string[] = []
    for (const key of listsToWrite()) {
      try {
        const there = (await readLists([key]))[key] ?? []
        const before = listsAsRead.current[key] ?? []
        if (listChanged(there, before) && listChanged(there, lists[key] ?? [])) {
          listsAsRead.current = { ...listsAsRead.current, [key]: there }
          refused.push(
            there.length === 0
              ? `${key}: cleared elsewhere. Save again to overwrite, or Cancel to reload.`
              : `${key}: changed elsewhere to "${there.join(', ')}". Save again to overwrite, or Cancel to reload.`,
          )
          continue
        }
        await writeList(key, lists[key] ?? [])
        listsAsRead.current = { ...listsAsRead.current, [key]: lists[key] ?? [] }
      } catch (err) {
        refused.push(`${key}: ${err instanceof Error ? err.message : String(err)}`)
      }
    }
    try {
      await writeSecrets(secrets, secretsAsSent.current)
    } catch (err) {
      refused.push(err instanceof Error ? err.message : String(err))
    } finally {
      const accepted = Object.entries(secretsAsSent.current).filter(([, value]) => value.length > 0)
      setStored((was) => ({ ...was, ...Object.fromEntries(accepted.map(([key]) => [key, true])) }))
      setHeld((typed) => ({ ...typed, ...Object.fromEntries(accepted.filter(([key, value]) => typed[key] === value).map(([key]) => [key, ''])) }))
    }
    if (refused.length > 0) throw new Error(refused.join(' '))
  }, [held, lists])

  useEffect(() => register(save, () => hasSecretChanges(held, secretsAsSent.current) || (listsRead && listsToWrite().length > 0)), [register, save, listsRead])

  const kept = (key: string) => (stored[key] ? KEPT : undefined)

  const [channels, setChannels] = useState<Channel[]>([])
  const [answered, setAnswered] = useState<unknown>(null)
  const [channelsUnread, setChannelsUnread] = useState<string | null>(null)
  const [agentsShort, setAgentsShort] = useState(false)
  const [unanswered, setUnanswered] = useState<string[]>([])
  useEffect(() => {
    let dropped = false
    reply({ type: 'agents' })
      .then((data) => {
        if (dropped) return
        setChannelsUnread(null)
        setAnswered(data)
        setAgentsShort((data as { whole?: unknown }).whole === false)
        const named = (data as { unanswered?: unknown }).unanswered
        setUnanswered(Array.isArray(named) ? named.filter((one): one is string => typeof one === 'string' && one.length > 0) : [])
        const rows = Array.isArray((data as { platforms?: unknown }).platforms) ? (data as { platforms: unknown[] }).platforms : []
        setChannels(
          rows.map((raw) => {
            const row = raw as Record<string, unknown>
            return { agent: String(row.agent ?? ''), platform: String(row.platform ?? ''), health: String(row.health ?? '') }
          }),
        )
      })
      .catch((err: unknown) => {
        if (dropped) return
        setChannelsUnread(
          'Channel status could not be read: ' +
            (err instanceof Error ? err.message : String(err)),
        )
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const ownChat = ownChatOf(answered)

  return (
    <PageActionScope needed="admin"><>
      <h4 className="fields__heading">Platforms</h4>
      {channelsUnread !== null ? <p className="hint">{withCodeSpans(channelsUnread)}</p> : null}
      {agentsShort ? <p className="hint" role="status">The list of agents may be incomplete: the agents folder could not be read whole.</p> : null}
      {unanswered.map((said) => (
        <p key={said} className="hint platformHealth" role="alert">
          {withCodeSpans(said)}
        </p>
      ))}
      {failed.length > 0 ? (
        <p className="hint">Stored tokens could not be read: {failed}</p>
      ) : read ? null : (
        <Reading what="which tokens are stored" />
      )}

      <div className="provs">
        {ownChat === null ? null : <OwnAgentChat own={ownChat} />}
        {(answered as { multi_agent?: unknown } | null)?.multi_agent === true ? <p className="hint">{MULTI_AGENT_ANSWERS_CHAT}</p> : null}
        <div className="prov">
          <div className="prov__head">
            <span className="prov__name">Who can reach the agent</span>
            <span className="prov__state">applies to every platform</span>
          </div>
          <div className="prov__body">
            {listsFailed.length > 0 ? <p className="hint" role="alert">The allowed lists could not be read: {listsFailed}</p> : null}
            {!listsRead && listsFailed.length === 0 ? <Reading what="the allowed lists" /> : null}
            {listsRead ? SHARED_LISTS.map((list) => <SharedList entries={lists[list.key] ?? []} key={list.key} list={list} onChange={(next) => putList(list.key, next)} />) : null}
            <OwnerChatApprovals heldOn={approvalsHeldOnOf(answered)} />
          </div>
        </div>

        {PLATFORMS.map((platform) => {
          const who = hasAnAnswerer(platform, stored, channels) ? answeredBy(answered, platform.key) : ''
          const state = liveState(platform, stored, channels)
          return (
            <div className="prov" role="group" aria-label={platform.label} key={platform.key}>
              <div className="prov__head">
                <span className="prov__name">{platform.label}</span>
                {who.length > 0 ? <span className="prov__state">{answeredBySays(who, answered)}</span> : null}
              </div>
              <div className="prov__body">
                {state.map((line) => (
                  <p key={line} className="hint platformHealth" role={line.includes(': down:') ? 'alert' : undefined}>
                    {withCodeSpans(line)}
                  </p>
                ))}
                <ConnectOwnChat platform={platform} connected={connectedTo(platform, channels) !== undefined} ready={platform.tokens.every((token) => stored[token.key]) && !channels.some((channel) => channel.platform === platform.key)} onPaired={heardAPairing} />
                {platform.tokens.map((token) => (
                  <Field
                    key={token.key}
                    label={token.label}
                    type="password"
                    autoComplete="new-password"
                    placeholder={stored[token.key] ? KEPT_MASKED : token.placeholder}
                    value={at(token.key)}
                    onChange={(next) => put(token.key, next)}
                    setting={token.key}
                    hint={kept(token.key) ?? token.needs}
                  />
                ))}
              </div>
            </div>
          )
        })}
      </div>
    </></PageActionScope>
  )
}

function FontSetting() {
  const id = useId()
  const sizeId = useId()
  const fontHintId = useId()
  const sizeHintId = useId()
  const [installed] = useState(() => {
    const names = availableFonts(FONTS.map((entry) => entry.label))
    const found = FONTS.filter((entry) => names.includes(entry.label))
    return found.length > 0 ? found : FONTS
  })
  const [font, setFont] = useState(installed[0].label)
  const typeAsRead = useRef<Held>({})
  const [size, setSize] = useState(SIZES[1].label)
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')
  const { markDirty, register } = useDraft()

  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readSettings(KEYS)
      .then((held) => {
        if (dropped) return
        const chosenFont = held['display.chat_font'] ?? ''
        const chosenSize = held['display.chat_size'] ?? ''
        if (chosenFont.length > 0) setFont(chosenFont)
        if (chosenSize.length > 0) setSize(chosenSize)
        typeAsRead.current = inEffect(held, {
          'display.chat_font': installed[0].label,
          'display.chat_size': SIZES[1].label,
        })
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [installed, reached])

  const save = useCallback(
    () =>
      writeSettings(
        { 'display.chat_font': font, 'display.chat_size': size },
        typeAsRead.current,
      ),
    [font, size],
  )

  useEffect(() => {
    if (!loaded) return
    return register(save, () => hasChanges({ 'display.chat_font': font, 'display.chat_size': size }, typeAsRead.current), () => 'write')
  }, [register, save, loaded])

  useEffect(() => {
    if (!loaded) return
    const chosen = installed.find((entry) => entry.label === font)
    document.documentElement.style.setProperty('--chat-font', chosen ? chosen.stack : font)
  }, [font, installed, loaded])

  useEffect(() => {
    if (!loaded) return
    const chosen = SIZES.find((entry) => entry.label === size)
    if (chosen) {
      document.documentElement.style.setProperty('--chat-size', `${chosen.px}px`)
    }
  }, [size, loaded])

  const fontChoices = installed.some((entry) => entry.label === font)
    ? installed.map((entry) => entry.label)
    : [font, ...installed.map((entry) => entry.label)]
  const sizeChoices = SIZES.some((entry) => entry.label === size)
    ? SIZES.map((entry) => entry.label)
    : [size, ...SIZES.map((entry) => entry.label)]

  if (!loaded && couldNotRead.length === 0) {
    return (
      <PageActionScope needed="admin"><>
        <h4 className="fields__heading fields__heading--major">Font</h4>
        <Reading what="the font settings" />
      </></PageActionScope>
    )
  }

  return (
    <PageActionScope needed="admin"><>
      <h4 className="fields__heading fields__heading--major">Font</h4>

      <CouldNotRead why={couldNotRead} />

      <div className="row">
        <label className="row__label" htmlFor={id}>
          Conversation font
        </label>
        <PageActionSelect needed="write"
          id={id}
          className="field select"
          value={font}
          aria-describedby={
            installed.some((entry) => entry.label === font) ? undefined : fontHintId
          }
          onChange={(event) => {
            setFont(event.target.value)
            markDirty()
          }}
        >
          {fontChoices.map((label) => (
            <option key={label} value={label}>
              {label}
            </option>
          ))}
        </PageActionSelect>
      </div>
      <RestartNotice setting="display.chat_font" />

      {installed.some((entry) => entry.label === font) ? null : (
        <p className="hint" id={fontHintId}>
          <code>{font}</code>: not available in this browser.
        </p>
      )}

      <div className="row">
        <label className="row__label" htmlFor={sizeId}>
          Conversation size
        </label>
        <PageActionSelect needed="write"
          id={sizeId}
          className="field select"
          value={size}
          aria-describedby={
            SIZES.some((entry) => entry.label === size) ? undefined : sizeHintId
          }
          onChange={(event) => {
            setSize(event.target.value)
            markDirty()
          }}
        >
          {sizeChoices.map((label) => (
            <option key={label} value={label}>
              {label}
            </option>
          ))}
        </PageActionSelect>
      </div>
      <RestartNotice setting="display.chat_size" />

      {SIZES.some((entry) => entry.label === size) ? null : (
        <p className="hint" id={sizeHintId}>
          <code>{size}</code>: not a listed size.
        </p>
      )}
    </></PageActionScope>
  )
}

export default function SettingsConfigurations() {
  return (
    <PageActionScope needed="admin"><section className="fields fields--grouped">
      <EmailSetting />

      <PlatformsSetting />

      <FontSetting />

    </section></PageActionScope>
  )
}
