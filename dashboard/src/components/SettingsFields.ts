import { reply } from '../daemon'
import { listIn } from '../answered'

export type Held = Record<string, string>

export type Row = { value: string; secret: boolean; held: boolean; set: boolean }

const waitingForRestart = new Set<string>()
const restartListeners = new Set<() => void>()

export function waitsForRestart(key: string): boolean {
  return waitingForRestart.has(key)
}

export function onRestartWaits(listener: () => void): () => void {
  restartListeners.add(listener)
  return () => {
    restartListeners.delete(listener)
  }
}

export type RestartWait = { session: string; agent?: string }

export type MovesTo = { from: number; to: number }

export type Restart = { state: 'scheduled' | 'waiting' | 'restarting'; waiting_for: RestartWait[]; why?: string; at?: number; failed?: boolean; moves_to?: MovesTo }

let restart: Restart | null = null

export function restartNow(): Restart | null {
  return restart
}

export function restartExpected(now: number = Date.now()): boolean {
  if (restart === null) return false
  if (restart.state === 'restarting') return true
  return restart.state === 'scheduled' && restart.at !== undefined && restart.at * 1000 <= now
}

export function restartPlanned(): boolean {
  return restart !== null
}

export function restartFrom(raw: unknown): Restart | null {
  if (raw === null || typeof raw !== 'object') return null
  const held = raw as Record<string, unknown>
  const state = held.state
  if (state !== 'scheduled' && state !== 'waiting' && state !== 'restarting') return null
  const waiting_for = (Array.isArray(held.waiting_for) ? held.waiting_for : []).flatMap((one): RestartWait[] => {
    const row = (one ?? {}) as Record<string, unknown>
    if (typeof row.session !== 'string' || row.session.length === 0) return []
    return [typeof row.agent === 'string' && row.agent.trim().length > 0 ? { session: row.session, agent: row.agent.trim() } : { session: row.session }]
  })
  const why = typeof held.why === 'string' && held.why.trim().length > 0 ? held.why.trim() : undefined
  const at = typeof held.at === 'number' && Number.isFinite(held.at) ? held.at : undefined
  const failed = held.failed === true
  const moves_to = anAddressToMoveTo(held.moves_to)
  return { state, waiting_for, ...(why === undefined ? {} : { why }), ...(at === undefined ? {} : { at }), ...(failed ? { failed } : {}), ...(moves_to === undefined ? {} : { moves_to }) }
}

function aPort(said: unknown): number | undefined {
  return typeof said === 'number' && Number.isInteger(said) && said > 0 && said < 65536 ? said : undefined
}

function anAddressToMoveTo(said: unknown): MovesTo | undefined {
  if (said === null || typeof said !== 'object') return undefined
  const from = aPort((said as Record<string, unknown>).from)
  const to = aPort((said as Record<string, unknown>).to)
  return from === undefined || to === undefined || from === to ? undefined : { from, to }
}

export type Here = { protocol: string; hostname: string; port: string }

export function restartMovesTo(here: Here | null | undefined): string | null {
  const next = restart?.moves_to
  if (next === undefined || here === null || here === undefined) return null
  if (here.protocol !== 'http:' && here.protocol !== 'https:') return null
  const port = here.port.length > 0 ? Number(here.port) : here.protocol === 'https:' ? 443 : 80
  if (port !== next.from) return null
  const host = here.hostname.includes(':') && !here.hostname.startsWith('[') ? '[' + here.hostname + ']' : here.hostname
  return here.protocol + '//' + host + ':' + next.to + '/'
}

function sameRestart(one: Restart | null, other: Restart | null): boolean {
  return JSON.stringify(one) === JSON.stringify(other)
}

function tellRestartListeners() {
  for (const listener of [...restartListeners]) listener()
}

function heardRestart(key: string, answer: unknown) {
  const waits = (answer as { daemon_restart?: unknown } | null)?.daemon_restart === true
  const next = waits ? restartFrom((answer as { restart?: unknown }).restart) ?? restart : restart
  if (waits === waitingForRestart.has(key) && sameRestart(next, restart)) return
  if (waits) waitingForRestart.add(key)
  else waitingForRestart.delete(key)
  restart = next
  tellRestartListeners()
}

export function heardASave(key: string, answer: unknown) {
  heardRestart(key, answer)
}

export function heardDaemonRestart(message: unknown) {
  const heard = restartFrom(message)
  const failedNow = heard?.state === 'waiting' && (restart?.state === 'restarting' || restart?.failed === true)
  const next = heard !== null && failedNow ? { ...heard, failed: true } : heard
  if (next === null || sameRestart(next, restart)) return
  restart = next
  tellRestartListeners()
}

export function restartDidNotHappen() {
  if (restart === null) return
  restart = null
  tellRestartListeners()
}

export function forgetRestarts() {
  if (waitingForRestart.size === 0 && restart === null) return
  waitingForRestart.clear()
  restart = null
  tellRestartListeners()
}

export async function readRows(keys: string[]): Promise<Record<string, Row>> {
  const data = (await reply({ type: 'settings', keys })) as { settings?: unknown }
  const rows = listIn(data, 'settings', 'settings')
  const out: Record<string, Row> = {}
  for (const raw of rows) {
    const row = raw as Record<string, unknown>
    const key = String(row.key ?? '')
    if (key.length === 0) continue
    const value = row.value
    out[key] = {
      value: value === null || value === undefined ? '' : String(value),
      secret: row.secret === true,
      held: row.held === true,
      set: row.set === true,
    }
  }
  const left = keys.filter((key) => key.length > 0 && !(key in out))
  if (left.length > 0) {
    throw new Error(`The daemon answered without ${left.join(', ')}.`)
  }
  return out
}

export async function readSettings(keys: string[]): Promise<Held> {
  const rows = await readRows(keys)
  const out: Held = {}
  for (const [key, row] of Object.entries(rows)) out[key] = row.value
  return out
}

const suppliedByThePage = new WeakMap<Held, Set<string>>()

export function inEffect(held: Held, supplied: Held): Held {
  const out: Held = { ...held }
  const filled = new Set<string>()
  for (const [key, value] of Object.entries(supplied)) {
    if ((held[key] ?? '').length === 0) {
      out[key] = value
      filled.add(key)
    }
  }
  suppliedByThePage.set(out, filled)
  return out
}

function settingsChanges(supplied: Held, held: Held): [string, string][] {
  return Object.entries(supplied).filter(([key, value]) => (held[key] ?? '') !== value)
}

function secretChanges(supplied: Held, held: Held): [string, string][] {
  return settingsChanges(supplied, held).filter(([, value]) => value.length > 0)
}

export function hasChanges(supplied: Held, held: Held): boolean {
  return settingsChanges(supplied, held).length > 0
}

export function hasSecretChanges(supplied: Held, held: Held): boolean {
  return secretChanges(supplied, held).length > 0
}

export async function writeSettings(changed: Held, inUse: Held): Promise<void> {
  const refused: string[] = []
  const kept: string[] = []
  const asked = settingsChanges(changed, inUse)
  if (asked.length === 0) return
  const now = await readSettings(asked.map(([key]) => key))
  for (const [key, value] of asked) {
    const there = now[key] ?? ''
    const stored = suppliedByThePage.get(inUse)?.has(key) ? '' : (inUse[key] ?? '')
    if (there !== stored && there !== value) {
      inUse[key] = there
      refused.push(
        there === ''
          ? `${key}: cleared elsewhere. Save again to overwrite, or Cancel to reload.`
          : `${key}: changed elsewhere to "${there}". Save again to overwrite, or Cancel to reload.`,
      )
      continue
    }
    try {
      heardRestart(key, await reply({ type: 'setting.set', key, value }))
      inUse[key] = value
      suppliedByThePage.get(inUse)?.delete(key)
      kept.push(key)
    } catch (err) {
      refused.push(`${key}: ${err instanceof Error ? err.message : String(err)}`)
      const after = await readSettings([key]).catch(() => null)
      if (after !== null && (after[key] ?? '') === value) {
        inUse[key] = value
        suppliedByThePage.get(inUse)?.delete(key)
      }
    }
  }
  if (refused.length === 0) return
  const also = kept.length > 0 ? ` Saved: ${kept.join(', ')}.` : ''
  throw new Error(`${refused.join(' ')}${also}`)
}

export async function writeSecrets(changed: Held, secrets: Held): Promise<void> {
  const refused: string[] = []
  for (const [key, value] of secretChanges(changed, secrets)) {
    try {
      heardRestart(key, await reply({ type: 'secret.set', key, value }))
      secrets[key] = value
    } catch (err) {
      refused.push(`${key}: ${err instanceof Error ? err.message : String(err)}`)
    }
  }
  if (refused.length > 0) throw new Error(refused.join(' '))
}

export async function readLists(keys: string[]): Promise<Record<string, string[]>> {
  const data = (await reply({ type: 'settings', keys })) as { settings?: unknown }
  const out: Record<string, string[]> = {}
  for (const raw of listIn(data, 'settings', 'settings')) {
    const row = raw as Record<string, unknown>
    const key = String(row.key ?? '')
    if (!keys.includes(key)) continue
    out[key] = Array.isArray(row.value) ? row.value.map((item) => String(item)) : []
  }
  const left = keys.filter((key) => !(key in out))
  if (left.length > 0) {
    throw new Error(`The daemon answered without ${left.join(', ')}.`)
  }
  return out
}

export function listChanged(supplied: string[], held: string[]): boolean {
  return supplied.length !== held.length || supplied.some((value, at) => value !== held[at])
}

export async function writeList(key: string, values: string[]): Promise<void> {
  heardRestart(key, await reply({ type: 'setting.set_list', key, values }))
}

export function changedSettingKeys(supplied: Held, held: Held): string[] {
  return settingsChanges(supplied, held).map(([key]) => key)
}
