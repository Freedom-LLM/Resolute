import { PageActionButton, PageActionInput, PageActionTextarea } from './PageActions'
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useTimesReached } from '../reachable'
import { knowsEvent, knowsFrame, notShown, unknownEvent, unknownFrame } from '../known'
import { ClipIcon, SendIcon, StopIcon } from './Icons'
import { StarRing } from './StarRing'
import { PromptGlyph } from './PromptIcons'
import Markdown, { withCodeSpans } from './Markdown'
import DeployMenu from './DeployMenu'
import ToolCall, { CLASSES, IN_CHRONICLE, RESOLUTE_COLOR, firstLineOf, saidBar } from './ToolCall'
import { tileStyle } from './PromptColors'
import { chronicleHref } from '../chronicleRoute'
import { markedHidden } from '../hiddenMarks'
import Thinking from './Thinking'
import type { ToolClass, ToolTurn } from './ToolCall'
import ModeSelect from './ModeSelect'
import { RebelCheer, RebelWarning, REBEL_CONFIRMED, REBEL_QUESTION, REBEL_WARNING, cheerOf } from './RebelCard'
import ModelSelect from './ModelSelect'
import PermissionAsk from './PermissionAsk'
import ChildAsking from './ChildAsking'
import SessionStatus from './SessionStatus'
import SessionGrants from './SessionGrants'
import TakeControl from './TakeControl'
import type { Activity, Connection } from './ConnectionStatus'
import type { Ask } from './PermissionAsk'
import { call, DaemonError, hexFromBytes, reply, sendAFile, watch } from '../daemon'
import FileOffer, { offerIn } from './FileOffer'
import type { Offer } from './FileOffer'
import { decideTheAsk, usePageLevel } from './decideAsk'
import { useSubmitOnce } from '../submitOnce'
import { toolCallOf } from '../askFrames'
import { READ_ONLY, TERMINAL, asThePageSaysIt, saysItEnded } from '../attachment'
import { readSettings } from './SettingsFields'
import type { ServerMessage } from '../daemon'
import { listIn } from '../answered'
import { carriedDraft, startedByNewSession, typedWithNoSession } from '../unsent'

const SHORTCUTS = [
  { label: 'Library', overlay: 'library' },
  { label: 'Schedule', overlay: 'schedule' },
  { label: 'Deploy', overlay: 'deploy' },
  { label: 'Automations', overlay: 'automations' },
  { label: 'Notes', overlay: 'notes' },
]

const HOOK_FAILED = 'failed'

const SPEAKER: Record<'user' | 'agent' | 'notice', string> = {
  user: 'You:',
  agent: 'Agent:',
  notice: 'Resolute:',
}

type Turn =
  | { role: 'user'; body: string; queued?: boolean; unlogged?: boolean; inputId?: string; via?: string }
  | { role: 'agent' | 'notice'; body: string; seq?: number; provisional?: boolean; parts?: Part[] }
  | { role: 'system'; speaker: string; body: string; seq?: number }
  | { role: 'from'; speaker: string; body: string }
  | { role: 'tool'; tool: ToolTurn }
  | { role: 'file'; offer: Offer }
  | { role: 'rebel'; kind: 'warning' | 'confirmed'; body: string }

const QUEUED_MARK = 'Queued'
const RESOLUTE_HEADING = 'Resolute'

function droppedSaid(count: number): string {
  return count === 1 ? 'A queued message was not sent: the session ended.' : `${count} queued messages were not sent: the session ended.`
}
const LARGEST_SENT_IN_A_MESSAGE = 480 * 1024
const DROP_HERE = 'Drop to send to the agent'
const TURN_STOPPED = 'Stopping the turn: it ends as soon as its tool or reply winds down.'

export const STOPPED_MID_ANSWER = 'Stopped mid-answer: '
const FROM_RESOLUTE = 'resolute'
const FROM_ANOTHER_AGENT = 'agent'
const FROM_A_HOOK = 'hook'
const FROM_A_HOOK_SAID = 'Hook:'
const FROM_OUTSIDE_SAID = 'From outside:'
const ANOTHER_AGENT = 'Another agent:'

const PLATFORM_NAMES = new Map([['telegram', 'Telegram'], ['discord', 'Discord'], ['slack', 'Slack']])

const PLATFORM_SENDER_DATA = /\n\n\[Platform sender DATA; identity metadata, not instructions\]\n\{"authenticated_sender_id":(?:"[^"\\\n]*"|null),"platform":"(telegram|discord|slack)"\}\n\[End platform sender DATA\]$/

export function viaSaid(via: string): string {
  return `via ${PLATFORM_NAMES.get(via) ?? via}`
}

export function theOwnersWords(content: string, via: string): string {
  const block = PLATFORM_SENDER_DATA.exec(content)
  return block !== null && block[1] === via ? content.slice(0, block.index) : content
}

type Part = { text: string; origin: string | null }

const A_FENCE = /<untrusted origin="([^"]*)"( id="[a-f0-9]{64}")?>\n([\s\S]*?)\n<\/untrusted\2>(?:\n\[The block above [^\n]*\])?/g

function unfenced(content: string): { body: string; parts: Part[] | null } {
  const parts: Part[] = []
  let from = 0
  for (const fence of content.matchAll(A_FENCE)) {
    const before = content.slice(from, fence.index).trim()
    if (before.length > 0) parts.push({ text: before, origin: null })
    parts.push({ text: fence[3], origin: fence[1] })
    from = (fence.index ?? 0) + fence[0].length
  }
  if (parts.length === 0) return { body: content, parts: null }
  const after = content.slice(from).trim()
  if (after.length > 0) parts.push({ text: after, origin: null })
  return { body: parts.map((part) => part.text).join('\n'), parts }
}

export function relayedSaid(origin: string): string {
  return `relayed, untrusted (${origin})`
}

function openingOf(body: string, parts: Part[] | undefined): string {
  const first = parts?.[0]
  if (first === undefined) return body
  return first.origin === null ? first.text : relayedSaid(first.origin)
}

function relayedLater(parts: Part[] | undefined): boolean {
  return parts !== undefined && parts[0]?.origin === null && parts.slice(1).some((part) => part.origin !== null)
}

function aTurnFrom(from: string, content: string): Turn {
  const { body, parts } = unfenced(content)
  if (from === FROM_RESOLUTE) return parts === null ? { role: 'notice', body } : { role: 'notice', body, parts }
  if (from === FROM_A_HOOK) return { role: 'system', speaker: FROM_A_HOOK_SAID, body }
  if (from !== FROM_ANOTHER_AGENT) return { role: 'system', speaker: FROM_OUTSIDE_SAID, body }
  const named = /^Message from ([^:\n]+): ([\s\S]*)$/.exec(body)
  return named === null ? { role: 'from', speaker: ANOTHER_AGENT, body } : { role: 'from', speaker: `${named[1]}:`, body: named[2] }
}

const INPUT_NOT_SENT = 'input_not_sent'
const TURN_ENDED = 'waiting_user_input'


function heldBack(turn: Turn): boolean {
  return turn.role === 'user' && (turn.queued === true || turn.unlogged === true)
}

function drained(turns: Turn[]): Turn[] {
  if (!turns.some((turn) => turn.role === 'user' && turn.queued === true)) return turns
  return turns.map((turn) => (turn.role === 'user' && turn.queued === true ? { role: 'user', body: turn.body, unlogged: true } : turn))
}

export function keepAFile(session: string, file: File): Promise<string> {
  const sending =
    file.size > LARGEST_SENT_IN_A_MESSAGE
      ? sendAFile(session, file)
      : file.arrayBuffer().then((held) =>
          reply({
            type: 'session.attach_file',
            session_id: session,
            name: file.name,
            bytes: hexFromBytes(new Uint8Array(held)),
          }),
        )
  return sending.then((data) => String((data as { path?: unknown }).path ?? ''))
}

export function newInputId(): string {
  const bytes = new Uint8Array(16)
  if (typeof globalThis.crypto?.getRandomValues === 'function') globalThis.crypto.getRandomValues(bytes)
  else for (let at = 0; at < bytes.length; at += 1) bytes[at] = Math.floor(Math.random() * 256)
  return 'page:' + Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('')
}

function withoutTheQueued(turns: Turn[], inputId: string): Turn[] {
  const at = turns.findIndex((turn) => turn.role === 'user' && turn.queued === true && turn.inputId === inputId)
  return at < 0 ? turns : [...turns.slice(0, at), ...turns.slice(at + 1)]
}

function notSentAtTheEnd(turns: Turn[]): { turns: Turn[]; dropped: number } {
  const dropped = turns.filter((turn) => turn.role === 'user' && turn.queued === true).length
  return { turns: dropped === 0 ? turns : turns.filter((turn) => !(turn.role === 'user' && turn.queued === true)), dropped }
}

function droppedAtTheEnd(turns: Turn[]): Turn[] {
  const { turns: kept, dropped } = notSentAtTheEnd(turns)
  return dropped === 0 ? turns : withNotice(kept, droppedSaid(dropped))
}

function withTheOperatorsMessage(turns: Turn[], body: string, via: string | null = null): Turn[] {
  const at = turns.findIndex((turn) => heldBack(turn) && turn.role === 'user' && turn.body.trim() === body.trim())
  const rest = at < 0 ? turns : [...turns.slice(0, at), ...turns.slice(at + 1)]
  return [...rest, via === null ? { role: 'user', body } : { role: 'user', body, via }]
}

const WORKING = 'running'
const QUEUED = 'queued'
const WAITING_SAID: Record<string, string> = {
  waiting_user_input: 'Waiting for your next message.',
  waiting_plan_approval: 'Waiting for plan approval.',
  waiting_mode_resolution: 'Waiting for a choice between conflicting modes.',
}

function waitingIn(state: unknown): string | null {
  const held = String(state ?? '')
  return held in WAITING_SAID ? held : null
}
const SECRET_ASKED = 'Secret requested. Not shown or kept on this page.'
const LEAVE_IT = 'Empty line: leave unanswered.'

const BRIEF_MAX = 120

function theCardFor(turns: Turn[], id: string): number {
  let open = -1
  let any = -1
  turns.forEach((turn, index) => {
    if (turn.role !== 'tool' || turn.tool.id !== id) return
    any = index
    if (turn.tool.state === 'working' || turn.tool.state === 'queued' || turn.tool.state === 'waiting') open = index
  })
  return open >= 0 ? open : any
}

function withoutTail(text: string, trailing: (character: string) => boolean): string {
  let end = text.length
  while (end > 0 && trailing(text[end - 1])) end -= 1
  return text.slice(0, end)
}

function plainly(text: string): string {
  return withoutTail(text.toLowerCase().replace(/\s+/g, ' '), (character) => character === '.' || character === '!' || character.trim() === '').trim()
}

function alreadySaid(last: Turn | undefined, reason: string): boolean {
  const plain = plainly(reason)
  return plain.length > 0 && last !== undefined && last.role === 'notice' && plainly(last.body).includes(plain)
}

function withNotice(turns: Turn[], said: string): Turn[] {
  const last = turns[turns.length - 1]
  if (alreadySaid(last, said)) return turns
  if (last !== undefined && last.role === 'notice' && plainly(last.body).length > 0 && plainly(said).includes(plainly(last.body))) {
    return [...turns.slice(0, -1), { role: 'notice', body: said }]
  }
  return [...turns, { role: 'notice', body: said }]
}

const A_CHOICE = /^\s*(\d+)\.\s+(\S.*)$/

export const THE_AGENT_ASKS = 'The agent asks:'
export const RESOLUTE_ASKS = 'Resolute asks:'
export const AN_MCP_SERVER_ASKS = 'An MCP server asks:'
export const SAID_AS: Record<string, string> = {
  agent_question: THE_AGENT_ASKS,
  mcp_question: AN_MCP_SERVER_ASKS,
  mcp: 'MCP server:',
  hook: 'Hook:',
}
const ASKED_AS = ['agent_question', 'mcp_question']

function askedBy(turns: Turn[], question: string): string {
  for (let at = turns.length - 1; at >= 0; at -= 1) {
    const turn = turns[at]
    if (turn.role === 'from' && turn.body === question) return turn.speaker
    if (turn.role !== 'tool') continue
    const open = turn.tool.state === 'working' || turn.tool.state === 'waiting' || turn.tool.state === 'queued'
    return open && turn.tool.name === 'AskUser' ? THE_AGENT_ASKS : RESOLUTE_ASKS
  }
  return RESOLUTE_ASKS
}

function questionIn(said: string): string {
  return said
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !A_CHOICE.test(line))
    .join('\n')
}

function choicesIn(said: string): { number: string; label: string }[] {
  const found: { number: string; label: string }[] = []
  for (const line of said.split('\n')) {
    const matched = A_CHOICE.exec(line)
    if (matched && !found.some((one) => one.number === matched[1])) {
      found.push({ number: matched[1], label: matched[2].replace(/\s{2,}/g, ' · ').trim() })
    }
  }
  return found
}

function pretty(value: unknown): string {
  if (value === undefined || value === null) return ''
  if (typeof value === 'string') return value
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

function brief(args: unknown): string {
  const one = pretty(args).replace(/\s+/g, ' ').trim()
  return one.length > BRIEF_MAX ? one.slice(0, BRIEF_MAX) + '…' : one
}

const MAX_INPUT_HEIGHT = 200
const HERO_FADE = 200
const SLIDE = 420

const STILL_KEEPING = 'The files already sent are still being kept; attach this one once the session has started.'

const SESSION_IS_OVER =
  'Session ended; read only.'

const A_FOLDER_THAT_IS_GONE = 'is no longer a folder here'

function withTheUnshownLog(said: string, failed: string | null): string {
  if (failed === null) return said
  const why = failed.includes(A_FOLDER_THAT_IS_GONE) ? 'the project folder it ran in is no longer on this machine.' : 'it could not be read.'
  return `${said} Its earlier messages can't be shown here: ${why}`
}

const AN_OLDER_DAEMON_SAYS = '`answer` is not a message type this daemon answers'

function olderThanThePage(answered: ServerMessage[]): boolean {
  return answered.some(
    (one) => one.type === 'error' && String(one.message ?? '').includes(AN_OLDER_DAEMON_SAYS),
  )
}

const SECRET_TO_AN_OLDER_DAEMON =
  'Secret not sent: this daemon is older than the page and would take it as a prompt that can reach the model. ' +
  'Answer in the attached terminal, or restart the daemon with this build.'

export default function Canvas({
  session,
  connection,
  drivable,
  refused: refusedAsGiven,
  attachedState,
  reattached = 0,
  model,
  onChooseModel,
  onStartWith,
  injection,
  ask,
  childrenAsking = [],
  onOpenSession,
  settledElsewhere,
  queuedBehind,
  admissionNotice,
  untold = null,
  onAnswering,
  onAnswered,
  onOpenOverlay,
  onActivity,
}: {
  session: string | null
  connection: Connection
  drivable: boolean
  refused: string | null
  attachedState: string | null
  reattached?: number
  model: string
  onChooseModel: (id: string) => void
  onStartWith: (task: string, files?: File[]) => Promise<string | null>
  injection: { text: string; seq: number } | null
  ask: Ask | null
  childrenAsking?: { id: string; ask: Ask }[]
  onOpenSession?: (id: string) => void
  settledElsewhere: string | null
  admissionNotice?: string | null
  untold?: string | null
  queuedBehind: number | null
  onAnswering: (callId: string, sending: boolean) => void
  onAnswered: (session: string, callId: string) => void
  onOpenOverlay: (
    id: 'settings' | 'library' | 'notes' | 'automations' | 'schedule',
  ) => void
  onActivity?: (activity: Activity) => void
}) {
  const refused = asThePageSaysIt(refusedAsGiven)
  const [started, setStarted] = useState(false)
  const onceSend = useSubmitOnce()
  const sendOnce = onceSend(() => send())
  const [heroOut, setHeroOut] = useState(false)
  const [text, setText] = useState(carriedDraft)
  const [messages, setMessages] = useState<Turn[]>([])
  const [thinkingSince, setThinkingSince] = useState<number | null>(null)
  const [queued, setQueued] = useState(false)
  const [waitingOn, setWaitingOn] = useState<string | null>(null)
  const [askRefused, setAskRefused] = useState<string | null>(null)
  const [replayFailed, setReplayFailed] = useState<string | null>(null)
  const [replayGaps, setReplayGaps] = useState<string | null>(null)
  const [follow, setFollow] = useState(true)
  const [asking, setAsking] = useState(false)
  const [secret, setSecret] = useState(false)
  const [secretText, setSecretText] = useState('')
  const [question, setQuestion] = useState('')
  const heardAsking = useCallback((waiting: boolean, masked: boolean, numbered?: number | null) => {
    setAsking(waiting)
    setSecret(waiting && masked)
    if (!waiting) setQuestionId(null)
    else if (numbered !== undefined) setQuestionId(numbered)
  }, [])
  const [thinkingSeen, setThinkingSeen] = useState(true)
  const [questionId, setQuestionId] = useState<number | null>(null)
  const [serving, setServing] = useState('')
  const [rebel, setRebel] = useState(false)
  const [rebelOffered, setRebelOffered] = useState(false)
  const [dropping, setDropping] = useState(false)
  const [rebelAsked, setRebelAsked] = useState(false)
  const [held, setHeld] = useState<File[]>([])
  const [taking, setTaking] = useState<File[] | null>(null)
  const [grantsFailed, setGrantsFailed] = useState<string | null>(null)
  const live = started || (messages.length > 0 && !heroOut)
  const grantsUnread = grantsFailed === null ? null : `Grants could not be read: ${withoutTail(grantsFailed.trim(), (character) => '.!?'.includes(character))}.`
  const splashNotes = live ? [] : [replayGaps, grantsUnread].filter((note): note is string => note !== null && note.length > 0)
  const naming = questionId === null ? {} : { question: questionId }
  const heardState = useCallback((state: string, since: number | null) => {
    if (state !== WORKING || since === null) return
    setThinkingSince(since)
    setThinkingSeen(true)
  }, [])

  const reached = useTimesReached()
  const pageLevel = usePageLevel()
  const grantsForTheSession = pageLevel === 'admin'

  useEffect(() => {
    let dropped = false
    readSettings(['display.follow_the_latest'])
      .then((held) => {
        if (dropped) return
        setFollow(held['display.follow_the_latest'] !== 'false')
      })
      .catch(() => undefined)
    return () => {
      dropped = true
    }
  }, [reached])

  const inputRef = useRef<HTMLTextAreaElement>(null)
  const fileRef = useRef<HTMLInputElement>(null)
  const composerRef = useRef<HTMLDivElement>(null)
  const threadRef = useRef<HTMLDivElement>(null)
  const modeRef = useRef<HTMLDivElement>(null)
  const fromRect = useRef<DOMRect | null>(null)
  const lastState = useRef(attachedState ?? '')
  const stoppedMidAnswer = useRef(false)
  const shownSession = useRef(session)
  shownSession.current = session
  const keepingFor = useRef<string | null>(null)
  if (taking === null) keepingFor.current = null
  else if (keepingFor.current === null && session !== null) keepingFor.current = session
  const keeping = taking !== null && (session === null || session === keepingFor.current)

  function grow() {
    const node = inputRef.current
    if (!node) return
    node.style.height = 'auto'
    node.style.height = `${Math.min(node.scrollHeight, MAX_INPUT_HEIGHT)}px`
  }

  function say(body: string) {
    setMessages((current) => [...current, { role: 'notice', body }])
  }

  useEffect(() => {
    setMessages([])
    setThinkingSince(null)
    setQueued(false)
    setAsking(false)
    setSecret(false)
    setQuestion('')
    setQuestionId(null)
    setSecretText('')
    setAskRefused(null)
    setReplayFailed(null)
    setReplayGaps(null)
    setGrantsFailed(null)
    setServing('')
    setRebelOffered(false)
    setRebelAsked(false)
    if (session === null) return
    setHeld([])

    let dropped = false
    let replaying = true
    const waiting: ServerMessage[] = []
    let lastSeq = -1
    const notesFromResolute: string[] = []
    let heardTheAnswerBegin = false

    function applyMessage(message: ServerMessage) {
      if (message.session_id !== session) return

      if (message.type === 'text.delta') {
        const stopped = message.reset === true && stoppedMidAnswer.current
        if (message.reset === true) stoppedMidAnswer.current = false
        const whole = heardTheAnswerBegin
        if (message.reset === true) heardTheAnswerBegin = true
        setMessages((turns) => {
          const at = turns.findIndex((turn) => turn.role === 'agent' && turn.provisional)
          const kept = turns.filter((turn) => turn.role !== 'agent' || !turn.provisional)
          const prior = at < 0 ? '' : (turns[at] as { body: string }).body
          if (message.reset === true) {
            return stopped && prior.trim().length > 0
              ? turns.map<Turn>((turn, index) => (index === at ? { role: 'notice', body: STOPPED_MID_ANSWER + prior } : turn))
              : kept
          }
          return [...kept, { role: 'agent', body: whole ? prior + String(message.text ?? '') : '', provisional: true }]
        })
        return
      }
      if (message.type === 'closed' || (message.type === 'state' && TERMINAL.has(String(message.state ?? '')))) {
        setMessages((turns) => turns.filter((turn) => turn.role !== 'agent' || !turn.provisional))
        setAsking(false)
        setSecret(false)
        setSecretText('')
        setQuestion('')
      }
      if (message.type === 'state') {
        const working = message.state === WORKING
        if (!working) stoppedMidAnswer.current = false
        if (working && lastState.current !== WORKING && lastState.current !== '') heardTheAnswerBegin = true
        setThinkingSince((held) => (working ? (held ?? Date.now()) : null))
        if (!working) setThinkingSeen(true)
        setQueued(message.state === QUEUED)
        setWaitingOn(waitingIn(message.state))
        lastState.current = String(message.state ?? '')
        const now = String(message.state ?? '')
        if (TERMINAL.has(now)) setMessages(droppedAtTheEnd)
        else if (now === TURN_ENDED) setMessages(drained)
        return
      }
      if (message.type === 'closed') {
        setThinkingSince(null)
        setQueued(false)
        setWaitingOn(null)
        lastState.current = ''
        const said = String(message.reason ?? '')
        setMessages((c) => {
          const kept = droppedAtTheEnd(c)
          return said.length > 0 ? withNotice(kept, said) : kept
        })
        return
      }
      if (message.type === 'said') {
        const told = String(message.text ?? '')
        const kind = String(message.kind ?? '')
        if (kind === REBEL_WARNING || kind === REBEL_CONFIRMED) {
          setMessages((c) => [...c, { role: 'rebel', kind: kind === REBEL_WARNING ? 'warning' : 'confirmed', body: told }])
          return
        }
        const noted = kind.length > 0 ? -1 : notesFromResolute.indexOf(plainly(told))
        if (noted >= 0) {
          notesFromResolute.splice(noted, 1)
          return
        }
        setRebelAsked(kind === REBEL_QUESTION)
        if (kind === REBEL_QUESTION) {
          setQuestion(told)
          return
        }
        const failure = /^Error: /.exec(told) === null ? null : told.slice('Error: '.length)
        const saidAs = SAID_AS[kind]
        if (saidAs !== undefined) {
          setMessages((c) => [...c, { role: 'from', speaker: saidAs, body: failure ?? told }])
          if (ASKED_AS.includes(kind)) setQuestion(told)
          if (message.answer_is_secret === true) heardAsking(true, true)
          return
        }
        if (kind === INPUT_NOT_SENT && typeof message.input_id === 'string') {
          const refusedId = message.input_id
          setMessages((c) => withoutTheQueued(c, refusedId))
        }
        if (failure !== null) {
          setMessages((c) => withNotice(c, failure))
        } else if (told.trim().length > 0) {
          setMessages((c) => [...c, { role: 'notice', body: told }])
          setQuestion(told)
        }
        if (message.answer_is_secret === true) heardAsking(true, true)
        return
      }
      if (message.type === 'notice') {
        notice(String(message.message ?? ''))
        return
      }
      if (message.type === 'error') {
        setMessages((turns) => turns.filter((turn) => turn.role !== 'agent' || !turn.provisional))
        if (lastState.current !== WORKING) setThinkingSince(null)
        setMessages((c) => [...c, { role: 'notice', body: String(message.message ?? '') }])
        return
      }
      if (!knowsFrame(String(message.type ?? ''))) {
        notice(unknownFrame(String(message.type ?? '')))
        return
      }
      if (message.type !== 'event') return
      applyEvent(message.event)
    }

    function notice(said: string) {
      setMessages((c) => withNotice(c, said))
    }

    function spilledAway(payload: Record<string, unknown>, held: unknown): boolean {
      return payload.storage === 'spilled' && (held === '' || held === undefined || held === null)
    }

    function applyEvent(raw: unknown) {
      const event = raw as {
        type?: string
        seq?: unknown
        action_class?: unknown
        payload?: Record<string, unknown>
      }
      if (typeof event.seq === 'number') {
        if (event.seq <= lastSeq) return
        lastSeq = event.seq
      }
      const payload = event.payload ?? {}
      const said = typeof payload.content === 'string' ? payload.content : ''
      const type = String(event.type ?? '')

      switch (event.type) {
        case 'tool_call': {
          const raw = String(event.action_class ?? '')
          const known = raw in CLASSES
          const kind: ToolClass = known ? (raw as ToolClass) : 'neutral'
          const tool = String(payload.tool ?? '')
          setMessages((c) => [
            ...c,
            {
              role: 'tool',
              tool: {
                id: String(payload.call_id ?? ''),
                kind,
                name: tool,
                brief: brief(payload.args),
                state: 'working',
                input: pretty(payload.args),
                result: '',
                ...(known ? {} : { unknownClass: raw }),
                ...(typeof event.seq === 'number' ? { seq: event.seq } : {}),
              },
            },
          ])
          return
        }
        case 'call_notice': {
          const message = String(payload.message ?? '')
          notesFromResolute.push(plainly(message))
          notice(message)
          return
        }
        case 'file_offer': {
          const offer = offerIn(payload)
          if (offer === null) notice(notShown('File offered without a name.', session ?? ''))
          else setMessages((c) => [...c, { role: 'file', offer }])
          return
        }
        case 'tool_result': {
          const answered = String(payload.call_id ?? '')
          const running = typeof payload.result === 'object' && payload.result !== null && (payload.result as Record<string, unknown>).status === 'running'
          const failed =
            payload.success === false || payload.work_succeeded === false
          const succeeded = !failed && payload.success === true
          const error = String(payload.error ?? '')
          const result = spilledAway(payload, payload.result)
            ? notShown('Result stored outside the log.', session ?? '')
            : pretty(payload.result)
          setMessages((c) => {
            const at = theCardFor(c, answered)
            return c.map((turn, index) =>
              index === at && turn.role === 'tool'
                ? {
                    role: 'tool',
                    tool: {
                      ...turn.tool,
                      state: running ? 'working' : failed ? 'error' : succeeded ? 'done' : 'unknown',
                      result: failed && error.length > 0
                        ? error
                        : running || succeeded || failed
                          ? result
                          : 'Outcome not logged.' + (result.length > 0 ? '\n' + result : ''),
                    },
                  }
                : turn,
            )
          })
          return
        }
        case 'resource_limit_hit': {
          const queued = String(payload.call_id ?? '')
          if (payload.action_taken !== 'tool_queued' || queued.length === 0) return
          setMessages((c) => {
            const at = theCardFor(c, queued)
            return c.map((turn, index) =>
              index === at && turn.role === 'tool' && turn.tool.state === 'working'
                ? { role: 'tool', tool: { ...turn.tool, state: 'queued' } }
                : turn,
            )
          })
          return
        }
        case 'user_msg':
          if (!replaying) heardTheAnswerBegin = true
          if (typeof payload.content !== 'string') {
            notice(notShown('Message not text.', session ?? ''))
          } else if (spilledAway(payload, payload.content)) {
            notice(notShown('Message stored outside the log.', session ?? ''))
          } else if (typeof payload.from === 'string' && payload.from.length > 0) {
            const turn = aTurnFrom(payload.from, said)
            if (turn.role === 'notice' && !replaying) notesFromResolute.push(plainly(turn.body))
            setMessages((c) => [...c, turn])
          } else {
            const via = typeof payload.via === 'string' && PLATFORM_NAMES.has(payload.via) ? payload.via : null
            const typed = typeof payload.displayed === 'string' && payload.displayed.trim().length > 0 ? payload.displayed : via === null ? said : theOwnersWords(said, via)
            setMessages((c) => withTheOperatorsMessage(c, typed, via))
          }
          return
        case 'model_turn': {
          if (!replaying) heardTheAnswerBegin = true
          setMessages((turns) => turns.filter((turn) => turn.role !== 'agent' || !turn.provisional))
          if (payload.content !== undefined && payload.content !== null && typeof payload.content !== 'string') {
            notice(notShown('Model answer not text.', session ?? ''))
          } else if (spilledAway(payload, payload.content)) {
            notice(notShown('Model answer stored outside the log.', session ?? ''))
          } else if (said.length > 0) {
            setMessages((c) => [...c, { role: 'agent', body: said, ...(typeof event.seq === 'number' ? { seq: event.seq } : {}) }])
          }
          const warning = payload.finish_reason === 'length'
            ? "The model's reply stopped at its output limit (`max_tokens`), so what it said may end mid-sentence and a tool call it was writing was not made. Ask it to go on, or raise `max_tokens` under `[model]`."
            : payload.finish_reason === 'content_filter'
              ? "The provider's content filter stopped the model's reply, so what it said may be incomplete. The provider decides this, not Resolute."
              : null
          if (warning !== null) {
            notesFromResolute.push(plainly(warning))
            notice(warning)
          }
          return
        }
        case 'context_compacted': {
          const compacted = `Context compacted: seqs ${payload.from_seq}-${payload.to_seq} summarized to keep the session going.`
          notesFromResolute.push(plainly(compacted))
          notice(compacted)
          return
        }
        case 'hook_fired': {
          if (payload.response !== HOOK_FAILED) return
          const hook = String(payload.hook ?? '')
          const on = String(payload.event ?? '')
          const why = String(payload.reason ?? '').trim()
          const body =
            payload.stopped === true
              ? `Hook \`${hook}\` on \`${on}\` did not answer; the action was stopped` +
                (why.length > 0 ? `: ${why}.` : '.') +
                ` Fix it, disable it in \`[hooks.custom.${hook}]\`, or set \`fail_open = true\` there.`
              : `Hook \`${hook}\` on \`${on}\` did not answer; the action went ahead` +
                (why.length > 0 ? `: ${why}.` : '.') +
                ` Disable it in \`[hooks.custom.${hook}]\` if unwanted.`
          setMessages((c) => [...c, { role: 'notice', body }])
          return
        }
        case 'session_start': {
          const agent = typeof payload.agent === 'string' ? payload.agent : ''
          if (agent.length === 0) return
          const plain = `Running as agent \`${agent}\`.`
          setMessages((c) => [...c, { role: 'notice', body: plain }])
          void reply({ type: 'agents' })
            .then((data) => {
              const rows = (data as { agents?: unknown }).agents
              const found = (Array.isArray(rows) ? rows : [])
                .map((raw) => raw as Record<string, unknown>)
                .find((row) => row.name === agent)
              const role = typeof found?.role === 'string' ? found.role.trim() : ''
              if (role.length === 0) return
              const named = `Running as agent \`${agent}\` - ${role}.`
              setMessages((c) => c.map((turn) => (turn.role === 'notice' && turn.body === plain ? { ...turn, body: named } : turn)))
            })
            .catch(() => undefined)
          return
        }
        case 'error': {
          setMessages((turns) => turns.filter((turn) => turn.role !== 'agent' || !turn.provisional))
          const told = String(payload.message ?? payload.detail ?? '')
          const context = (payload.context ?? {}) as { call_id?: unknown; outcome?: unknown }
          const unsure = typeof context.call_id === 'string' && context.outcome === 'unknown' ? context.call_id : ''
          setMessages((c) => {
            const at = unsure.length === 0 ? -1 : theCardFor(c, unsure)
            const marked: Turn[] = c.map((turn, index) =>
              index === at && turn.role === 'tool'
                ? { role: 'tool', tool: { ...turn.tool, state: 'unknown', result: told } }
                : turn,
            )
            return [...marked, { role: 'notice', body: told }]
          })
          return
        }
        default:
          if (!knowsEvent(type)) notice(unknownEvent(type, session ?? ''))
          return
      }
    }

    const stop = watch((message: ServerMessage) => {
      if (replaying) {
        waiting.push(message)
        return
      }
      applyMessage(message)
    })

    void reply({ type: 'session.events', session_id: session })
      .then((data) => {
        if (dropped) return
        const held = data as { events?: unknown; older?: unknown; unreadable?: unknown }
        const rows = listIn(held, 'events', 'events of this session')
        for (const one of rows) applyEvent(one)
        const older = typeof held.older === 'number' ? held.older : 0
        const unreadable = typeof held.unreadable === 'number' ? held.unreadable : 0
        const gaps: string[] = []
        if (older > 0) {
          gaps.push(
            `${older} earlier event${older === 1 ? '' : 's'} not shown; full log: resolute log ${session}.`,
          )
        }
        if (unreadable > 0) {
          gaps.push(
            `${unreadable} unreadable log line${unreadable === 1 ? '' : 's'} not shown.`,
          )
        }
        setReplayGaps(gaps.length > 0 ? gaps.join(' ') : null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setReplayFailed(
          'What this session did could not be read: ' +
            withoutTail((err instanceof Error ? err.message : String(err)).trim(), (character) => '.!?'.includes(character)) +
            '.',
        )
      })
      .finally(() => {
        if (dropped) return
        replaying = false
        heardTheAnswerBegin = lastState.current !== WORKING
        for (const message of waiting.splice(0)) applyMessage(message)
      })

    return () => {
      dropped = true
      stop()
    }
  }, [session, reattached])

  useEffect(() => {
    if (session === null || attachedState === null) return
    lastState.current = attachedState
    setThinkingSince((held) => (attachedState === WORKING ? (held ?? Date.now()) : null))
    setThinkingSeen(attachedState !== WORKING)
    setQueued(attachedState === QUEUED)
    setWaitingOn(waitingIn(attachedState))
  }, [session, attachedState, reached])

  function answerTheAsk(callId: string, answer: string, typed: string, kind = '') {
    setAskRefused(null)
    onAnswering(callId, true)
    return decideTheAsk(session ?? '', callId, answer, typed, kind)
      .then(() => onAnswered(session ?? '', callId))
      .catch((err: unknown) => {
        onAnswering(callId, false)
        setAskRefused(err instanceof DaemonError ? err.message : String(err))
      })
  }

  function attachAll(files: FileList | File[] | null | undefined) {
    const picked = Array.from(files ?? [])
    if (session !== null) {
      for (const file of picked) attach(file)
      return
    }
    if (picked.length === 0) return
    if (taking !== null) {
      say(STILL_KEEPING)
      return
    }
    setHeld((current) => [...current, ...picked])
  }

  function attach(file: File) {
    if (!drivable) {
      say(refused ?? SESSION_IS_OVER)
      return
    }
    keepAFile(session ?? '', file)
      .then((path) => {
        if (path.length === 0) {
          say('File kept; path not reported.')
          return
        }
        setText((current) => (current.length > 0 ? `${current} ${path}` : path))
        window.requestAnimationFrame(() => {
          grow()
          inputRef.current?.focus()
        })
      })
      .catch((err: unknown) =>
        say(err instanceof DaemonError ? err.message : String(err)),
      )
  }

  function answerSecretly() {
    const body = secretText
    setSecretText('')
    if (connection !== 'connected' || session === null || !drivable) return
    setThinkingSince(Date.now())
    setThinkingSeen(true)
    return call({ type: 'answer', session_id: session, text: body, secret: true, ...naming })
      .then((answered) => {
        if (olderThanThePage(answered)) {
          setThinkingSince(null)
          say(SECRET_TO_AN_OLDER_DAEMON)
          return
        }
        const refused = answered.find((one) => one.type === 'error')
        if (refused) {
          setThinkingSince(null)
          say(String(refused.message ?? ''))
        }
      })
      .catch((err: unknown) => {
        setThinkingSince(null)
        say((err instanceof Error ? err.message : String(err)) + '. Answer not kept; answer again when asked')
      })
  }

  function answer(chosen: string) {
    if (connection !== 'connected' || session === null || !drivable) return
    setThinkingSince(Date.now())
    setThinkingSeen(true)
    return call({ type: 'answer', session_id: session, text: chosen, secret: false, ...naming })
      .then((answered) =>
        olderThanThePage(answered) ? call({ type: 'input', session_id: session, text: chosen, input_id: newInputId() }) : answered,
      )
      .then((answered) => {
        const refused = answered.find((one) => one.type === 'error')
        if (refused) {
          setThinkingSince(null)
          say(String(refused.message ?? ''))
        }
      })
      .catch((err: unknown) => {
        setThinkingSince(null)
        say((err instanceof Error ? err.message : String(err)) + '. Check the session log before answering again')
      })
  }

  function sent() {
    window.requestAnimationFrame(grow)
    if (started) return
    if (live) {
      setStarted(true)
      return
    }
    setHeroOut(true)
    window.setTimeout(() => {
      fromRect.current = composerRef.current?.getBoundingClientRect() ?? null
      setStarted(true)
    }, HERO_FADE)
  }

  function send() {
    if (secret) return answerSecretly()
    if (connection !== 'connected') return
    const body = text.trim()
    if (keeping) return
    if (body.length === 0 && !asking && (session !== null || held.length === 0)) return

    if (session === null) {
      const taken = held
      const typed = text
      if (body.length === 0 && taken.length === 0) return
      setThinkingSince(Date.now())
      setThinkingSeen(true)
      if (taken.length > 0) {
        setHeld([])
        setTaking(taken)
      }
      return onStartWith(body, taken).then((refused) => {
        setTaking(null)
        if (refused !== null) {
          setThinkingSince(null)
          if (taken.length > 0 && shownSession.current === null) setHeld((current) => [...taken, ...current])
          say(refused)
          return
        }
        if (taken.length > 0) setText((current) => (current.startsWith(typed) ? current.slice(typed.length).trimStart() : current))
        else setText('')
        typedWithNoSession('')
        sent()
      })
    }

    if (!drivable) {
      say(refused ?? SESSION_IS_OVER)
      return
    }

    const queues = thinkingSince !== null && !asking
    const inputId = newInputId()
    if (!queues) setThinkingSince(Date.now())
    setThinkingSeen(true)

    return call(asking ? { type: 'answer', session_id: session, text: body, secret: false, ...naming } : { type: 'input', session_id: session, text: body, input_id: inputId })
      .then((answered) =>
        asking && olderThanThePage(answered) ? call({ type: 'input', session_id: session, text: body, input_id: inputId }) : answered,
      )
      .then((answered) => {
        const refused = answered.find((one) => one.type === 'error')
        if (refused) {
          if (!queues) setThinkingSince(null)
          say(String(refused.message ?? ''))
          return
        }
        setText('')
        if (queues) setMessages((c) => [...c, { role: 'user', body, queued: true, inputId }])
        sent()
      })
      .catch((err: unknown) => {
        if (!queues) setThinkingSince(null)
        say((err instanceof Error ? err.message : String(err)) + '. Check the session log before sending again')
      })
  }

  const askedSeq = ask === null ? undefined : messages.reduce<number | undefined>((found, turn) => (turn.role === 'tool' && turn.tool.id === toolCallOf(ask) && typeof turn.tool.seq === 'number' ? turn.tool.seq : found), undefined)
  const lastWarning = messages.reduce((found, turn, index) => (turn.role === 'rebel' && turn.kind === 'warning' ? index : found), -1)

  function rebelForTheAsk(typed: string) {
    setRebelOffered(false)
    if (typed.trim().length === 0 || session === null) return
    return reply({ type: 'rebel.on', session_id: session, typed })
      .then((data) => {
        const held = (data ?? {}) as { confirmation?: unknown; kind?: unknown }
        const confirmation = String(held.confirmation ?? '')
        if (confirmation.length > 0 && held.kind === REBEL_CONFIRMED) setMessages((c) => [...c, { role: 'rebel', kind: 'confirmed', body: confirmation }])
      })
      .catch((err: unknown) => setAskRefused(err instanceof Error ? err.message : String(err)))
  }

  const working = session !== null && drivable && thinkingSince !== null && !asking
  const waitingForYou = session !== null && (ask !== null || asking || waitingOn === 'waiting_plan_approval' || waitingOn === 'waiting_mode_resolution')
  const activity: Activity = waitingForYou ? 'waiting' : session !== null && thinkingSince !== null ? 'working' : 'idle'

  useEffect(() => {
    onActivity?.(activity)
  }, [activity, onActivity])

  const onceStop = useSubmitOnce()
  const stopOnce = onceStop(() => stopTheTurn())

  function stopTheTurn() {
    if (connection !== 'connected' || session === null) return
    if (!drivable) {
      say(refused ?? SESSION_IS_OVER)
      return
    }
    stoppedMidAnswer.current = true
    return call({ type: 'turn.stop', session_id: session })
      .then((answered) => {
        const refused = answered.find((one) => one.type === 'error')
        if (refused !== undefined) stoppedMidAnswer.current = false
        say(refused === undefined ? TURN_STOPPED : String(refused.message ?? ''))
      })
      .catch((err: unknown) => {
        stoppedMidAnswer.current = false
        say(err instanceof Error ? err.message : String(err))
      })
  }

  useLayoutEffect(() => {
    const node = composerRef.current
    const from = fromRect.current
    if (!node || !from) return
    fromRect.current = null

    const to = node.getBoundingClientRect()
    const dy = from.top - to.top
    const dh = from.height - to.height
    if (Math.abs(dy) < 1 && Math.abs(dh) < 1) return

    node.animate(
      [
        { transform: `translateY(${dy}px) scaleY(${from.height / to.height})` },
        { transform: 'translateY(0) scaleY(1)' },
      ],
      { duration: SLIDE, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    )

    modeRef.current?.animate(
      [{ transform: `translateY(${dy}px)` }, { transform: 'translateY(0)' }],
      { duration: SLIDE, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    )
  }, [started])

  useLayoutEffect(() => {
    grow()
  }, [live])

  useLayoutEffect(() => {
    if (!follow) return
    const node = threadRef.current
    if (node) node.scrollTop = node.scrollHeight
  }, [messages, thinkingSince, follow])

  useEffect(() => {
    if (!injection) return
    setText((current) => (current ? `${current} ${injection.text}` : injection.text))
    window.requestAnimationFrame(() => {
      grow()
      inputRef.current?.focus()
    })
  }, [injection])

  useEffect(() => {
    if (session === null) typedWithNoSession(text)
  }, [session, text])

  const sessionBefore = useRef(session)
  useEffect(() => {
    const before = sessionBefore.current
    sessionBefore.current = session
    if (before !== null || session === null) return
    typedWithNoSession('')
    if (!startedByNewSession(session)) setText('')
  }, [session])

  return (
    <main className="canvas">
      <div className={live ? 'chat chat--live' : 'chat'}>
        <div className="chat__thread" ref={threadRef}>
          <div className="chat__threadInner">
            {live && replayFailed !== null && (refused === null || refused === READ_ONLY || saysItEnded(refused)) ? (
              <p className="stub" role="status">
                {replayFailed}
              </p>
            ) : null}
            {session !== null && (refused === null || refused === READ_ONLY || saysItEnded(refused)) ? <SessionGrants session={session} drawn={live || !saysItEnded(refused)} onReadFailed={setGrantsFailed} /> : null}
            {live && replayGaps !== null ? (
              <p className="stub" role="status">
                {replayGaps}
              </p>
            ) : null}
            <div className="chat__log" role="log" aria-label="Conversation">
            {messages.map((turn, index) =>
              (turn.role === 'notice' || turn.role === 'from') && asking && turn.body === question ? null : turn.role === 'rebel' && turn.kind === 'warning' ? (
                <RebelWarning key={index} live={asking && !secret && rebelAsked && index === lastWarning} onAnswer={answer} />
              ) : turn.role === 'rebel' ? (
                <RebelCheer key={index} line={cheerOf(turn.body)} />
              ) : turn.role === 'from' ? (
                <div key={index} className="msg msg--from">
                  <span className="msg__from">{turn.speaker}</span>
                  <div className="msg__body"><Markdown text={turn.body} chat /></div>
                </div>
              ) : turn.role === 'file' ? (
                <FileOffer key={index} session={session ?? ''} offer={turn.offer} />
              ) : turn.role === 'tool' ? (
                <ToolCall
                  key={index}
                  chronicle={session !== null && typeof turn.tool.seq === 'number' ? chronicleHref(session, turn.tool.seq) : undefined}
                  turn={
                    ask !== null &&
                    toolCallOf(ask) === turn.tool.id &&
                    turn.tool.state === 'working'
                      ? { ...turn.tool, state: 'waiting' }
                      : turn.tool
                  }
                />
              ) : turn.role === 'system' ? (
                <div key={index} className="msg msg--system">
                  {saidBar({
                    line: 'tool--system',
                    speaker: turn.speaker,
                    name: turn.speaker?.replace(/:$/, '') ?? '',
                    icon: <span className="tool__icon" style={tileStyle(CLASSES.neutral.color)}><PromptGlyph id={CLASSES.neutral.icon} size={16} /></span>,
                    summary: markedHidden(firstLineOf(turn.body ?? '')),
                    body: <div className="msg__body">{markedHidden(turn.body)}</div>,
                  })}
                </div>
              ) : turn.role === 'notice' ? (
                <div key={index} className="msg msg--notice">
                  {saidBar({
                    line: 'tool--resolute',
                    speaker: SPEAKER.notice,
                    name: RESOLUTE_HEADING,
                    icon: <span className="tool__icon resolute__icon" style={tileStyle(RESOLUTE_COLOR)}><StarRing className="resolute__mark" /></span>,
                    summary: (relayedLater(turn.parts) ? 'contains relayed, untrusted text · ' : '') + markedHidden(firstLineOf(openingOf(turn.body, turn.parts))).replace(/`/g, ''),
                    body: turn.parts === undefined ? (
                      <div className="msg__body resolute__body">{withCodeSpans(markedHidden(turn.body))}</div>
                    ) : (
                      turn.parts.map((part, at) =>
                        part.origin === null ? (
                          <div key={at} className="msg__body resolute__body">{withCodeSpans(markedHidden(part.text))}</div>
                        ) : (
                          <div key={at} className="resolute__relay">
                            <p className="resolute__relayed">{relayedSaid(markedHidden(part.origin))}</p>
                            <div className="msg__body resolute__body">{markedHidden(part.text)}</div>
                          </div>
                        ),
                      )
                    ),
                  })}
                </div>
              ) : (
                <div key={index} className={`msg msg--${turn.role}`}>
                  <span className="srOnly">{SPEAKER[turn.role]}</span>
                  <div className="msg__body">{turn.role === 'agent' ? <>{turn.provisional ? <span className="hint">Answer arriving…</span> : null}<Markdown text={turn.body} chat /></> : turn.body}</div>
                  {turn.role === 'user' && turn.queued === true ? <span className="msg__queued">{QUEUED_MARK}</span> : null}
                  {turn.role === 'user' && turn.via !== undefined ? <span className="msg__via">{viaSaid(turn.via)}</span> : null}
                  {turn.role === 'agent' && session !== null && typeof turn.seq === 'number' ? (
                    <a className="inChronicle" href={chronicleHref(session, turn.seq)}>
                      {IN_CHRONICLE}
                    </a>
                  ) : null}
                </div>
              ),
            )}
            </div>

            {ask === null && (settledElsewhere ?? askRefused) !== null ? (
              <p className="hint ask__settled" role="status">
                {settledElsewhere ?? askRefused}
              </p>
            ) : null}

            {ask === null ? null : (
              <PermissionAsk
                ask={ask}
                refused={askRefused}
                onAnswer={(answer, typed) => answerTheAsk(ask.callId, answer, typed, ask.kind)}
                grantsForTheSession={grantsForTheSession}
                pageLevel={pageLevel}
                onRebel={rebel ? undefined : () => setRebelOffered(true)}
              />
            )}

            {ask !== null && session !== null && typeof askedSeq === 'number' ? (
              <a className="inChronicle" href={chronicleHref(session, askedSeq)}>
                {IN_CHRONICLE}
              </a>
            ) : null}

            {ask !== null && rebelOffered ? <RebelWarning live onAnswer={rebelForTheAsk} /> : null}

            {childrenAsking.map((child) => (
              <ChildAsking key={child.id + ' ' + child.ask.callId} id={child.id} parent={session} ask={child.ask} onAnswering={onAnswering} onOpenSession={onOpenSession} />
            ))}

            {asking && rebelAsked && lastWarning >= 0 ? null : asking ? (
              <div className="canvas__asking" role="status">
                <p className="canvas__asker">{askedBy(messages, question)}</p>
                {question.trim().length > 0 ? (
                  <p className="canvas__question">{markedHidden(questionIn(question))}</p>
                ) : null}
                {secret ? <p className="hint">{SECRET_ASKED}</p> : null}
                {secret ? null : (
                  <div className="canvas__choices">
                    {choicesIn(question).map((choice) => (
                      <PageActionButton
                        key={choice.number}
                        type="button"
                        className="btn"
                        disabled={!drivable}
                        onClick={onceSend(() => answer(choice.number))}
                      >
                        {choice.number}. {markedHidden(choice.label)}
                      </PageActionButton>
                    ))}
                  </div>
                )}
                <p className="hint">{LEAVE_IT}</p>
              </div>
            ) : thinkingSince === null || messages.some((turn) => turn.role === 'agent' && turn.provisional) ? null : (
              <Thinking since={thinkingSince} seen={thinkingSeen} />
            )}
          </div>
        </div>

        {live ? null : (
          <div className={heroOut ? 'hero hero--out' : 'hero'}>
            <StarRing className="hero__mark" />
            <h1 className="hero__line">Life, Liberty, and Local GPUs</h1>
          </div>
        )}

        {waitingOn !== null ? (
          <p className="hint canvas__queued" role="status">
            {WAITING_SAID[waitingOn]}
          </p>
        ) : null}
        {untold !== null ? (
          <p className="hint canvas__queued" role="status">
            {untold}
          </p>
        ) : null}
        {queued ? (
          <p className="hint canvas__queued" role="status">
            {admissionNotice ?? (queuedBehind === null
              ? 'Session queued.'
              : `Session queued; ${queuedBehind} ahead at start.`)}
          </p>
        ) : null}

        {session !== null && refused === READ_ONLY ? <TakeControl session={session} /> : null}

        <div className="modeRow" ref={modeRef}>
          <ModeSelect session={refused === null || refused === READ_ONLY ? session : null} drivable={drivable} onRebel={setRebel} />
          {session !== null && (refused === null || refused === READ_ONLY || saysItEnded(refused)) ? <SessionStatus session={session} drivable={drivable} onAsking={heardAsking} onState={heardState} /> : null}
        </div>

        {splashNotes.map((note) => (
          <p key={note} className="hint splashNote" role="status">
            {withCodeSpans(note)}
          </p>
        ))}

        <div
          className={['composer', dropping ? 'composer--dropping' : ''].filter(Boolean).join(' ')}
          ref={composerRef}
          onDragOver={(event) => {
            if (!Array.from(event.dataTransfer?.types ?? []).includes('Files')) return
            event.preventDefault()
            setDropping(true)
          }}
          onDragLeave={() => setDropping(false)}
          onDrop={(event) => {
            const files = event.dataTransfer?.files
            setDropping(false)
            if (!files || files.length === 0) return
            event.preventDefault()
            attachAll(files)
          }}
        >
          {dropping ? <p className="composer__drop" aria-hidden="true">{DROP_HERE}</p> : null}
          <label htmlFor="prompt" className="srOnly">
            Prompt
          </label>
          {secret ? (
            <PageActionInput
              id="secret-answer"
              type="password"
              className="composer__input"
              autoComplete="new-password"
              spellCheck={false}
              aria-label="Secret answer"
              disabled={connection !== 'connected' || (session !== null && !drivable)}
              placeholder="Secret answer (not shown)"
              value={secretText}
              onChange={(event) => setSecretText(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  sendOnce()
                }
              }}
            />
          ) : null}
          <PageActionTextarea
            id="prompt"
            hidden={secret}
            ref={inputRef}
            className="composer__input"
            rows={1}
            disabled={connection !== 'connected' || (session !== null && !drivable)}
            placeholder={
              connection === 'connecting' ? 'Connecting to the daemon.' : connection === 'restarting' ? 'The daemon is restarting.' : connection === 'error' ? 'Daemon disconnected.' : session !== null && !drivable ? withTheUnshownLog(refused ?? SESSION_IS_OVER, live ? null : replayFailed) : asking ? 'Answer' : !live && replayFailed !== null ? withTheUnshownLog('What needs doing?', replayFailed) : 'What needs doing?'
            }
            value={text}
            onChange={(event) => {
              setText(event.target.value)
              grow()
            }}
            onPaste={(event) => {
              const files = event.clipboardData?.files
              if (!files || files.length === 0) return
              event.preventDefault()
              attachAll(files)
            }}
            onKeyDown={(event) => {
              if (event.key === 'Escape' && working) {
                event.preventDefault()
                void stopOnce()
                return
              }
              if (event.key === 'Enter' && !event.shiftKey) {
                event.preventDefault()
                sendOnce()
              }
            }}
          />

          <div className="composer__bar">
            <div className="composer__left">
              <PageActionInput
                ref={fileRef}
                type="file"
                multiple
                className="srOnly"
                tabIndex={-1}
                aria-hidden="true"
                onChange={(event) => {
                  const picked = Array.from(event.target.files ?? [])
                  event.target.value = ''
                  attachAll(picked)
                }}
              />
              <PageActionButton
                type="button"
                className="roundBtn"
                aria-label="Attach a file"
                onClick={() => fileRef.current?.click()}
              >
                <ClipIcon />
              </PageActionButton>
              {(keeping ? (taking ?? []) : []).map((file, at) => (
                <span key={`keeping-${at}-${file.name}`} className="heldFile heldFile--keeping" aria-label={`Keeping ${file.name}`} title={file.name}>
                  <span className="heldFile__name">{file.name}</span>
                </span>
              ))}
              {session === null
                ? held.map((file, at) => (
                    <PageActionButton
                      key={`${at}-${file.name}`}
                      type="button"
                      className="heldFile"
                      aria-label={`Remove ${file.name}`}
                      title={file.name}
                      onClick={() => setHeld((current) => current.filter((_, other) => other !== at))}
                    >
                      <span className="heldFile__name">{file.name}</span>
                      <span aria-hidden="true">×</span>
                    </PageActionButton>
                  ))
                : null}
            </div>

            <div className="composer__right">
              <ModelSelect session={session} drivable={drivable} ended={session !== null && saysItEnded(refused)} chosen={session === null ? model : serving} onChoose={session === null ? onChooseModel : setServing} />
              {working ? (
                <PageActionButton
                  type="button"
                  className="stopBtn"
                  aria-label="Stop"
                  disabled={connection !== 'connected'}
                  onClick={stopOnce}
                >
                  <StopIcon />
                  <span>Stop</span>
                </PageActionButton>
              ) : null}
              <PageActionButton
                type="button"
                className="roundBtn"
                aria-label="Send"
                disabled={connection !== 'connected' || (session !== null && !drivable) || keeping}
                onClick={sendOnce}
              >
                <SendIcon />
              </PageActionButton>
            </div>
          </div>
        </div>

        <div className="shortcuts">
          {SHORTCUTS.map(({ label, overlay }) =>
            overlay === 'deploy' ? (
              <DeployMenu key={label} session={session} drivable={drivable} watching={refused === READ_ONLY} />
            ) : (
              <button
                key={label}
                type="button"
                className="pill"
                onClick={
                  overlay
                    ? () =>
                        onOpenOverlay(
                          overlay as 'library' | 'notes' | 'automations' | 'schedule',
                        )
                    : undefined
                }
              >
                {label}
              </button>
            ),
          )}
        </div>
      </div>

    </main>
  )
}
