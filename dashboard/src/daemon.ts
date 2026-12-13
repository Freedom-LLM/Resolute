import { aPairingIsUnderWay, forgetDevice, pinIdentity, pinnedIdentity, freshSignInKey, keepDevice, keepTheSignInKey, keptDevice, keptDeviceKey, preparedSignInKey, shelvedSignInKey, signedHello } from './deviceSecret'
export { KEPT_IN_REACH, keepsTheSignInKeyOutOfReach } from './deviceSecret'
import { readableName } from './browserName'
import { personKeySaid } from './personKey'
import { aChallenge, CHALLENGE_HEADER, NOT_SIGNED_HERE, NOT_THIS_MACHINE, proofOf, trusted } from './daemonIdentity'
export type ServerMessage = {
  type: string
  [field: string]: unknown
}

export type ClientMessage = {
  type: string
  [field: string]: unknown
}

const LAUNCH_FRAGMENT = '#t='
const TOKEN_HEADER = 'X-Resolute-Token'
const LONGEST_WAIT_FOR_AN_ANSWER_MS = 30000
const LONGEST_SILENCE_MS = 3000

let token: string | null = null
let exchanging: Promise<void> | null = null
let renewing: Promise<void> | null = null
let launch: string | null = null
let thisDeviceId = ''
let passwordStanding: PasswordToGive | null = null
let lockedUntilMs = 0
let resetSaid = ''
let shortestSaid = 1
let pairsWithThePassword: string | null = null
let signingInAfterARestart = false
let keyFromTheLink: string | null = null
const passwordListeners = new Set<() => void>()

export type PasswordToGive = 'unset' | 'ask'

export const RESET_ON_THE_MACHINE = 'resolute setup credentials'

export class DaemonError extends Error {
  readonly again: boolean

  constructor(message: string, again = false) {
    super(message)
    this.again = again
  }
}

export class PageLocked extends DaemonError {
  constructor() {
    super('Enter your user password on this page to unlock Resolute.')
  }
}

function requireUnlocked(): void {
  if (passwordStanding !== null) throw new PageLocked()
}

export class PasswordRefused extends DaemonError {
  readonly triesLeft: number | undefined

  constructor(message: string, triesLeft: number | undefined) {
    super(message)
    this.triesLeft = triesLeft
  }
}

export class NeedsThePin extends DaemonError {
  readonly challenge: unknown

  constructor(message: string, challenge: unknown) {
    super(message)
    this.challenge = challenge
  }
}

export function tookTooLong(ms: number): string {
  return (
    'The daemon did not answer within ' +
    Math.round(ms / 1000) +
    ' seconds; what is on screen is not what it holds. It may still be doing what was asked: ' +
    'check before resending. Run resolute daemon status on the machine to see what it is doing.'
  )
}

export function withinTheBound<T>(work: Promise<T>, ms: number, stop: () => void): Promise<T> {
  let timer = 0
  const bound = new Promise<never>((_settle, refuse) => {
    timer = window.setTimeout(() => {
      refuse(new DaemonError(tookTooLong(ms)))
      stop()
    }, ms)
  })
  return Promise.race([work, bound]).finally(() => {
    window.clearTimeout(timer)
  })
}

export const NOT_REACHED =
  'The daemon is not answering here. Retrying. Start: `resolute daemon start`. Address: `resolute dashboard`.'

function unreached(signal: AbortSignal): (err: unknown) => never {
  return (err: unknown) => {
    if (signal.aborted) throw err
    throw new DaemonError(NOT_REACHED, true)
  }
}

async function answering(path: string, init: RequestInit): Promise<Response> {
  const held = new AbortController()
  return withinTheBound(
    fetch(path, { ...init, signal: held.signal }).catch(unreached(held.signal)),
    LONGEST_WAIT_FOR_AN_ANSWER_MS,
    () => held.abort(),
  )
}

export const A_RELOAD_DROPPED_THE_SIGN_IN =
  'Reloading closed this page (a printed link signs in once). Run `resolute dashboard` and open the whole new address.'

function arrivedByAReload(): boolean {
  if (typeof performance === 'undefined' || typeof performance.getEntriesByType !== 'function') return false
  const [arrival] = performance.getEntriesByType('navigation') as PerformanceNavigationTiming[]
  return arrival?.type === 'reload'
}

const KEY_IN_THE_LINK = '&k='

function theFragment(): string {
  const hash = window.location.hash
  if (!hash.startsWith(LAUNCH_FRAGMENT)) return ''
  const typed = hash.slice(LAUNCH_FRAGMENT.length)
  let decoded = typed
  try {
    decoded = decodeURIComponent(typed)
  } catch {
    decoded = typed
  }
  return decoded.replace(/\s+/g, '')
}

function launchToken(): string {
  return theFragment().split('&')[0]
}

function theKeyTheLinkCarries(): string | null {
  const fragment = theFragment()
  const at = fragment.indexOf(KEY_IN_THE_LINK)
  if (at < 0) return null
  const key = fragment.slice(at + KEY_IN_THE_LINK.length).split('&')[0]
  return /^[0-9a-f]{64}$/.test(key) ? key : null
}

export function reloadOnALaterLaunchLink(): () => void {
  const arrived = () => {
    if (launchToken().length > 0) window.location.reload()
  }
  window.addEventListener('hashchange', arrived)
  return () => window.removeEventListener('hashchange', arrived)
}

function forgetTheFragment() {
  const bare = window.location.pathname + window.location.search
  window.history.replaceState(null, '', bare)
}

function said(body: unknown, fallback: string): string {
  if (body !== null && typeof body === 'object') {
    const error = (body as { error?: unknown }).error
    if (typeof error === 'string' && error.length > 0) return error
  }
  return fallback
}

async function bodyOf(answered: Response): Promise<unknown> {
  const text = await answered.text()
  if (text.length === 0) return null
  try {
    return JSON.parse(text) as unknown
  } catch {
    throw new DaemonError(
      'The daemon answered ' +
        answered.status +
        ' with something that is not JSON.',
    )
  }
}

export function aRestartIsUnderWay(): void {
  signingInAfterARestart = true
}

export function signInAgainAfterARestart(): void {
  signingInAfterARestart = true
  token = null
  launch = ''
  exchanging = null
  renewing = null
}

export function authorize(): Promise<void> {
  exchanging = exchanging ?? asking()
  return exchanging
}

function asking(): Promise<void> {
  const mine: Promise<void> = exchange().catch((err: unknown) => {
    if (exchanging === mine) exchanging = null
    throw err
  })
  return mine
}

export function renew(held?: string | null): Promise<void> {
  if (held !== undefined && held !== null && token !== null && token !== held) {
    return exchanging ?? Promise.resolve()
  }
  if (renewing !== null) return renewing
  const pending = launch?.length === 0 ? farewell().then(asking) : asking()
  renewing = pending
  exchanging = pending
  return pending.finally(() => { if (renewing === pending) renewing = null })
}

export type SignInStanding = 'no-link' | 'spent-link' | 'other'

export function signInStanding(): SignInStanding {
  if (token !== null || launch === null || keptDevice() !== '' || keptDeviceKey() !== null) return 'other'
  return launch.length > 0 || arrivedByAReload() ? 'spent-link' : 'no-link'
}

export function needsToPair(): boolean {
  return token === null && launch !== null && keptDevice() === '' && keptDeviceKey() === null
}

async function unauthorizedJson(path: string, fields: Record<string, unknown>): Promise<Record<string, unknown>> {
  const answered = await answering(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(fields),
  })
  const body = await bodyOf(answered)
  if (!answered.ok) throw new DaemonError(said(body, 'The daemon refused that request.'), (body as { again?: unknown } | null)?.again === true)
  return (body ?? {}) as Record<string, unknown>
}

export async function certificateFingerprint(): Promise<string | null> {
  const answered = await answering('/api/certificate', { method: 'GET' })
  const body = await bodyOf(answered)
  if (!answered.ok) throw new DaemonError(said(body, 'The daemon refused to say which certificate it serves.'))
  const fingerprint = (body as { fingerprint?: unknown } | null)?.fingerprint
  return typeof fingerprint === 'string' && fingerprint.length > 0 ? fingerprint : null
}

export async function askToPair(label: string): Promise<{ pairing: string; code: string }> {
  const body = await unauthorizedJson('/api/pair', { label, sign_in_key: await freshSignInKey() })
  return { pairing: String(body.pairing ?? ''), code: String(body.code ?? '') }
}

export async function pairingApproved(pairing: string): Promise<boolean> {
  const body = await unauthorizedJson('/api/pair/wait', { pairing })
  if (body.approved !== true) return false
  if (typeof body.device === 'string') {
    keepDevice(body.device)
    return true
  }
  if (typeof body.device_id !== 'string' || body.device_id.length === 0) return false
  await keepTheSignInKey(body.device_id)
  return true
}

export async function devices(fields: Record<string, unknown>): Promise<Record<string, unknown>> {
  await authorize()
  requireUnlocked()
  if (token === null) throw new DaemonError('This browser has no token to send.')
  const answered = await answering('/api/devices', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', [TOKEN_HEADER]: token },
    body: JSON.stringify(fields),
  })
  const body = await bodyOf(answered)
  const challenge = (body as { challenge?: unknown } | null)?.challenge
  if (answered.status === 403 && challenge !== undefined) {
    const message = (body as { message?: unknown }).message
    throw new NeedsThePin(typeof message === 'string' && message.length > 0 ? message : 'This needs this device\'s PIN.', challenge)
  }
  if (!answered.ok) {
    if (passwordAskedAgain(body)) throw new PageLocked()
    throw new DaemonError(said(body, 'The daemon refused that request.'))
  }
  return (body ?? {}) as Record<string, unknown>
}

async function aKeyToEnroll(): Promise<string | null> {
  try {
    if (await aPairingIsUnderWay()) return null
    const key = await freshSignInKey()
    return typeof key === 'string' && key.length > 0 ? key : null
  } catch {
    return null
  }
}

async function keepWhatTheDaemonPaired(id: string): Promise<boolean> {
  try {
    await keepTheSignInKey(id)
    return true
  } catch {
    return false
  }
}

function thisBrowsersName(): string {
  return readableName(typeof navigator === 'undefined' ? '' : navigator.userAgent)
}

async function exchange(): Promise<void> {
  if (launch === null) {
    launch = launchToken()
    keyFromTheLink = theKeyTheLinkCarries()
    forgetTheFragment()
  }
  const key = launch.length === 0 ? keptDeviceKey() : null
  const device = launch.length === 0 && key === null ? keptDevice() : ''
  let challenge = ''
  const hello = (fields: Record<string, unknown>) => {
    challenge = aChallenge()
    const headers: Record<string, string> = challenge.length > 0 ? { 'Content-Type': 'application/json', [CHALLENGE_HEADER]: challenge } : { 'Content-Type': 'application/json' }
    return answering('/api/hello', { method: 'POST', headers, body: JSON.stringify(fields) })
  }
  const vouchedFor = (body: unknown) => {
    const pinned = keyFromTheLink ?? pinnedIdentity()
    const proof = proofOf(body, challenge, window.location.origin, pinned)
    if (trusted(proof, pinned, signingInAfterARestart)) return proof
    if (proof.proof === 'unsigned' && pinned === null) throw new DaemonError(NOT_SIGNED_HERE)
    throw new DaemonError(NOT_THIS_MACHINE, true)
  }
  if ((keyFromTheLink ?? pinnedIdentity()) !== null) vouchedFor(await bodyOf(await hello({ only_prove: true })))
  const moving = key !== null && 'seed' in key ? await shelvedSignInKey() : null
  const enrolling = launch.length > 0 && token === null && keptDevice() === '' && keptDeviceKey() === null ? await aKeyToEnroll() : null
  const launching = enrolling === null ? { launch } : { launch, sign_in_key: enrolling, label: thisBrowsersName() }
  let answered = await hello(key !== null ? { device_id: key.id } : device.length > 0 ? { device, sign_in_key: await preparedSignInKey() } : token === null ? launching : { launch, token })
  let body = await bodyOf(answered)
  let proof = vouchedFor(body)
  const nonce = (body as { nonce?: unknown } | null)?.nonce
  if (key !== null && answered.ok && typeof nonce === 'string' && nonce.length > 0) {
    const signature = await signedHello(key, nonce, window.location.origin, moving)
    answered = await hello(moving === null ? { device_id: key.id, nonce, signature } : { device_id: key.id, nonce, signature, sign_in_key: moving })
    body = await bodyOf(answered)
    proof = vouchedFor(body)
  }
  if (!answered.ok && proof.proof === 'proved' && (key !== null || device.length > 0) && (body as { paired?: unknown }).paired === false) await forgetDevice()
  if (!answered.ok && launch.length === 0 && token === null && key === null && device.length === 0 && arrivedByAReload()) {
    throw new DaemonError(A_RELOAD_DROPPED_THE_SIGN_IN)
  }
  if (!answered.ok) {
    throw new DaemonError(
      said(body, 'The daemon refused this browser.'),
      (body as { again?: unknown }).again === true,
    )
  }
  const minted = (body as { token?: unknown }).token
  if (typeof minted !== 'string' || minted.length === 0) {
    throw new DaemonError('The daemon authorized this browser without a token.')
  }
  if (proof.proof === 'proved' && (pinnedIdentity() === null || proof.key === keyFromTheLink)) pinIdentity(proof.key)
  keyFromTheLink = null
  signingInAfterARestart = false
  token = minted
  heardThePasswordStanding(body)
  pairsWithThePassword = enrolling !== null && (body as { pairs_with_the_password?: unknown }).pairs_with_the_password === true ? enrolling : null
  const named = (body as { this_device?: unknown }).this_device
  thisDeviceId = typeof named === 'string' ? named : ''
  if ((device.length > 0 || moving !== null) && thisDeviceId.length > 0) await keepTheSignInKey(thisDeviceId)
  const paired = (body as { device_id?: unknown }).device_id
  if (enrolling !== null && typeof paired === 'string' && paired.length > 0) await keepWhatTheDaemonPaired(paired)
  const next = (body as { launch?: unknown }).launch
  if (typeof next === 'string' && next.length > 0) launch = next
}

type PasswordFields = { password_required?: unknown; password_set?: unknown; locked_seconds?: unknown; reset_command?: unknown; password_shortest?: unknown }

function asPasswordToGive(body: unknown): PasswordToGive | null {
  const held = (body ?? {}) as PasswordFields
  if (held.password_required !== true) return null
  return held.password_set === false ? 'unset' : 'ask'
}

function heardTheLock(body: unknown): void {
  const held = (body ?? {}) as PasswordFields
  const seconds = held.locked_seconds
  if (typeof seconds === 'number') lockedUntilMs = seconds > 0 ? Date.now() + seconds * 1000 : 0
  if (typeof held.reset_command === 'string' && held.reset_command.length > 0) resetSaid = held.reset_command
  const shortest = held.password_shortest
  if (typeof shortest === 'number' && Number.isInteger(shortest) && shortest > 0) shortestSaid = shortest
}

function heardThePasswordStanding(body: unknown): void {
  passwordStanding = asPasswordToGive(body)
  heardTheLock(body)
}

function passwordAskedAgain(body: unknown): boolean {
  const asked = asPasswordToGive(body)
  if (asked === null) return false
  passwordStanding = asked
  heardTheLock(body)
  for (const listener of [...passwordListeners]) listener()
  return true
}

export function passwordToGive(): PasswordToGive | null {
  return passwordStanding
}

export function lockedForMs(): number {
  return Math.max(0, lockedUntilMs - Date.now())
}

export function shortestPassword(): number {
  return shortestSaid
}

export function resetCommand(): string {
  return resetSaid.length > 0 ? resetSaid : RESET_ON_THE_MACHINE
}

export function onPasswordAsked(listener: () => void): () => void {
  passwordListeners.add(listener)
  return () => {
    passwordListeners.delete(listener)
  }
}

function saidAboutThePassword(body: unknown): string {
  const message = (body as { message?: unknown } | null)?.message
  return typeof message === 'string' && message.length > 0 ? message : said(body, 'The daemon refused that password.')
}

export async function givePassword(action: 'set' | 'unlock', password: string): Promise<string | null> {
  await authorize()
  if (token === null) throw new DaemonError('This browser has no token to send.')
  const answered = await answering('/api/devices', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', [TOKEN_HEADER]: token },
    body: JSON.stringify({
      action: action === 'set' ? 'password_setup' : 'unlock',
      password,
      ...(pairsWithThePassword === null ? {} : { sign_in_key: pairsWithThePassword, label: thisBrowsersName() }),
    }),
  })
  const body = await bodyOf(answered)
  heardTheLock(body)
  if (!answered.ok) {
    const left = (body as { tries_left?: unknown } | null)?.tries_left
    throw new PasswordRefused(saidAboutThePassword(body), typeof left === 'number' ? left : undefined)
  }
  passwordStanding = null
  lockedUntilMs = 0
  const paired = (body as { device_id?: unknown } | null)?.device_id
  if (pairsWithThePassword !== null && typeof paired === 'string' && paired.length > 0) {
    pairsWithThePassword = null
    if (thisDeviceId.length === 0) thisDeviceId = paired
    await keepWhatTheDaemonPaired(paired)
  }
  return personKeySaid(body)
}

export function thisDevice(): string {
  return thisDeviceId
}

export function authorized(): boolean {
  return token !== null
}

export function currentToken(): string | null {
  return token
}

async function put(message: ClientMessage): Promise<Response> {
  requireUnlocked()
  if (token === null) throw new DaemonError('This browser has no token to send.')
  return answering('/api/call', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', [TOKEN_HEADER]: token },
    body: JSON.stringify(message),
  })
}

const writtenByThisPage: string[] = []
const MOST_WRITES_KEPT = 64
const repliesInFlight = new Set<Promise<void>>()

export function writtenHere(revision: string): boolean {
  return writtenByThisPage.includes(revision)
}

export function repliesSettled(): Promise<void> {
  return Promise.all([...repliesInFlight]).then(() => undefined)
}

function aReplyInFlight(): () => void {
  let settle = () => {}
  const held = new Promise<void>((resolve) => {
    settle = resolve
  })
  repliesInFlight.add(held)
  return () => {
    repliesInFlight.delete(held)
    settle()
  }
}

function keepTheRevisions(messages: ServerMessage[]): void {
  for (const one of messages) {
    const revision = one.type === 'reply' ? (one.data as { revision?: unknown } | null)?.revision : undefined
    if (typeof revision !== 'string' || revision.length === 0 || writtenByThisPage.includes(revision)) continue
    writtenByThisPage.push(revision)
    if (writtenByThisPage.length > MOST_WRITES_KEPT) writtenByThisPage.shift()
  }
}

export async function call(message: ClientMessage): Promise<ServerMessage[]> {
  const replied = aReplyInFlight()
  try {
    await authorize()
    const held = token
    let answered = await put(message)
    if (answered.status === 401) {
      await renew(held)
      answered = await put(message)
    }
    const body = await bodyOf(answered)
    if (!answered.ok) {
      if (answered.status === 401) token = null
      if (passwordAskedAgain(body)) throw new PageLocked()
      throw new DaemonError(said(body, 'The daemon refused that request.'))
    }
    const messages = (body as { messages?: unknown }).messages
    if (!Array.isArray(messages)) {
      throw new DaemonError('The daemon answered without the messages it was asked for.')
    }
    keepTheRevisions(messages as ServerMessage[])
    return messages as ServerMessage[]
  } finally {
    replied()
  }
}

export function notRead(fields: string[]): string {
  return (
    'Done, except for ' +
    fields.join(', ') +
    ' (not read by the daemon, not done). Do not resend. Reload the page, or restart the ' +
    'daemon with the binary that served it.'
  )
}

const listeners = new Set<(told: string) => void>()

export function onNotRead(listener: (told: string) => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function tellIgnored(data: unknown): void {
  const held = (data as { ignored_fields?: unknown } | null)?.ignored_fields
  if (!Array.isArray(held) || held.length === 0) return
  const told = notRead(held.map((one) => String(one)))
  for (const listener of listeners) listener(told)
}

export async function reply(message: ClientMessage): Promise<unknown> {
  const answered = await call(message)
  for (const one of answered) {
    if (one.type === 'error') {
      throw new DaemonError(String(one.message ?? 'The daemon refused that request.'))
    }
    if (one.type === 'reply') {
      tellIgnored(one.data)
      return one.data
    }
  }
  throw new DaemonError('The daemon answered that request with nothing to read.')
}

export async function ok(message: ClientMessage): Promise<void> {
  for (const one of await call(message)) {
    if (one.type === 'error') {
      throw new DaemonError(String(one.message ?? 'The daemon refused that request.'))
    }
    if (one.type === 'reply') tellIgnored(one.data)
  }
}

export type StoreName = 'prompts' | 'notes' | 'automations' | 'schedule'

export async function store(
  which: StoreName,
  action: string,
  args: Record<string, unknown> = {},
): Promise<Record<string, unknown>> {
  const data = await reply({ type: 'store', store: which, action, args })
  return (data ?? {}) as Record<string, unknown>
}

export function farewell(): Promise<void> {
  if (token === null) return Promise.resolve()
  const held = token
  token = null
  exchanging = null
  return fetch('/api/bye', {
    method: 'POST',
    headers: { [TOKEN_HEADER]: held },
    keepalive: true,
  })
    .then(() => undefined)
    .catch(() => undefined)
}

const watchers = new Set<(message: ServerMessage) => void>()

export function watch(fn: (message: ServerMessage) => void): () => void {
  watchers.add(fn)
  return () => {
    watchers.delete(fn)
  }
}

export function deliver(message: ServerMessage): void {
  for (const watcher of [...watchers]) watcher(message)
}

export type Gone = 'retry' | 'stop'

export type StreamHandlers = {
  onMessage: (message: ServerMessage) => void
  onOpen?: () => void
  onGone: (why: string | null, gone: Gone) => void
}

export function stream(handlers: StreamHandlers): () => void {
  const controller = new AbortController()
  let stopped = false

  const run = async () => {
    await authorize()
    if (stopped || passwordStanding !== null) return
    if (token === null) {
      handlers.onGone('This browser has no token to send.', 'stop')
      return
    }
    const answered = await withinTheBound(
      fetch('/api/stream', {
        headers: { [TOKEN_HEADER]: token },
        signal: controller.signal,
      }).catch(unreached(controller.signal)),
      LONGEST_WAIT_FOR_AN_ANSWER_MS,
      () => controller.abort(),
    )
    if (stopped) return
    if (!answered.ok) {
      const body = await bodyOf(answered)
      if (answered.status === 401) token = null
      if (passwordAskedAgain(body)) return
      handlers.onGone(
        said(body, 'The daemon closed this stream.'),
        'retry',
      )
      return
    }
    if (answered.body === null) {
      handlers.onGone('The daemon opened a stream with no body to read.', 'retry')
      return
    }
    handlers.onOpen?.()

    const reader = answered.body.getReader()
    const decoder = new TextDecoder()
    let held = ''
    let ended = false

    while (!ended) {
      const chunk = await withinTheBound(reader.read(), LONGEST_SILENCE_MS, () =>
        controller.abort(),
      )
      if (stopped) return
      ended = chunk.done
      if (chunk.value !== undefined) {
        held += decoder.decode(chunk.value, { stream: true })
      }
      let at = held.indexOf('\n')
      while (at !== -1) {
        const line = held.slice(0, at).trim()
        held = held.slice(at + 1)
        if (line.length > 0) {
          handlers.onMessage(JSON.parse(line) as ServerMessage)
        }
        at = held.indexOf('\n')
      }
    }
    handlers.onGone(null, 'retry')
  }

  run().catch((err: unknown) => {
    if (stopped) return
    handlers.onGone(err instanceof Error ? err.message : String(err), 'retry')
  })

  return () => { stopped = true; controller.abort() }
}

export function bytesFromHex(hex: string): Uint8Array {
  const out = new Uint8Array(Math.floor(hex.length / 2))
  for (let at = 0; at < out.length; at += 1) {
    out[at] = parseInt(hex.slice(at * 2, at * 2 + 2), 16)
  }
  return out
}

async function withTheToken(path: string, init: RequestInit): Promise<Response> {
  await authorize()
  requireUnlocked()
  const held = token
  const go = () => {
    requireUnlocked()
    return answering(path, { ...init, headers: { ...(init.headers ?? {}), [TOKEN_HEADER]: token ?? '' } })
  }
  let answered = await go()
  if (answered.status === 401) {
    await renew(held)
    answered = await go()
  }
  return answered
}

export async function offeredFile(session: string, offer: string): Promise<Blob> {
  const answered = await withTheToken(
    '/api/file?session=' + encodeURIComponent(session) + '&offer=' + encodeURIComponent(offer),
    { method: 'GET' },
  )
  if (!answered.ok) throw new DaemonError(said(await bodyOf(answered), 'The daemon did not hand over that file.'))
  return answered.blob()
}

export async function sendAFile(session: string, file: File): Promise<unknown> {
  const answered = await withTheToken(
    '/api/upload?session=' + encodeURIComponent(session) + '&name=' + encodeURIComponent(file.name),
    { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file },
  )
  const body = await bodyOf(answered)
  if (!answered.ok) throw new DaemonError(said(body, 'The daemon did not take that file.'))
  return body
}

export function hexFromBytes(bytes: Uint8Array): string {
  let out = ''
  for (const byte of bytes) out += byte.toString(16).padStart(2, '0')
  return out
}

export function textFromHex(hex: string): string {
  return new TextDecoder().decode(bytesFromHex(hex))
}
