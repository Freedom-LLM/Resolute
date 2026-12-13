import { useEffect, useState } from 'react'
import { reply } from '../daemon'
import { useTimesReached } from '../reachable'
import { PageActionScope } from './PageActions'
import { withCodeSpans } from './Markdown'
import Switch from './Switch'

export const SHARED_MEMORY_SAYS =
  'What your assistant remembers about you and how you like to work. Only your own assistant reads it unless you turn it on for an agent.'

export const NO_AGENT_INSTALLED = 'No agent is installed here. `resolute agent install <path>` adds one.'

export const OWN_AGENT_SAYS = 'default, owns this install'

export const ONE_AGENT_ONLY = 'This install runs one agent: yours answers every chat and platform. More agents come with multi-agent, which is off.'
type Row = { name: string; role: string; reads: boolean }

export function installedAgents(data: unknown): Row[] {
  const rows = (data as { agents?: unknown } | null)?.agents
  return (Array.isArray(rows) ? rows : [])
    .map((raw) => (raw ?? {}) as Record<string, unknown>)
    .filter((row) => row.installed === true && typeof row.name === 'string' && row.name.length > 0)
    .map((row) => ({ name: String(row.name), role: typeof row.role === 'string' ? row.role : '', reads: row.shared_memory === true }))
}

export function ownAgentName(data: unknown): string {
  const own = (data as { own_agent?: unknown } | null)?.own_agent
  const name = own !== null && typeof own === 'object' ? (own as { name?: unknown }).name : undefined
  return typeof name === 'string' ? name.trim() : ''
}

export function multiAgent(data: unknown): boolean | null {
  const said = (data as { multi_agent?: unknown } | null)?.multi_agent
  return typeof said === 'boolean' ? said : null
}

export default function SettingsAgents() {
  const reached = useTimesReached()
  const [rows, setRows] = useState<Row[] | null>(null)
  const [many, setMany] = useState<boolean | null>(null)
  const [ownName, setOwnName] = useState('')
  const [failed, setFailed] = useState<string | null>(null)
  const [said, setSaid] = useState<{ text: string; refused: boolean }>({ text: '', refused: false })
  const [busy, setBusy] = useState<string | null>(null)

  useEffect(() => {
    let dropped = false
    reply({ type: 'agents' })
      .then((data) => {
        if (dropped) return
        setRows(installedAgents(data))
        setMany(multiAgent(data))
        setOwnName(ownAgentName(data))
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  function turn(name: string, reads: boolean) {
    setBusy(name)
    setSaid({ text: '', refused: false })
    return reply({ type: 'agent.shared_memory', agent: name, reads })
      .then((data) => {
        const now = (data as { shared_memory?: unknown } | null)?.shared_memory === true
        setRows((held) => (held ?? []).map((row) => (row.name === name ? { ...row, reads: now } : row)))
        setSaid({ text: now ? `${name} now reads your shared memory.` : `${name} no longer reads your shared memory.`, refused: false })
      })
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setBusy(null))
  }

  return (
    <PageActionScope needed="admin">
      <section className="fields" aria-label="Agents">
        {failed === null && rows !== null && ownName.length > 0 ? (
          <>
            <h4 className="fields__heading">Your agent</h4>
            <div className="row">
              <span className="row__label">
                {ownName}
                <span className="hint"> ({OWN_AGENT_SAYS})</span>
              </span>
            </div>
          </>
        ) : null}
        {failed === null && rows !== null && many === false ? <p className="hint">{ONE_AGENT_ONLY}</p> : null}
        <h4 className="fields__heading">Shared memory</h4>
        <p className="hint">{SHARED_MEMORY_SAYS}</p>
        {failed !== null ? <p className="hint" role="alert">{withCodeSpans(`The agents could not be read: ${failed}`)}</p> : null}
        {failed === null && rows === null ? <p className="hint" role="status">Reading the agents.</p> : null}
        {rows !== null && rows.length === 0 && many !== false ? <p className="hint">{withCodeSpans(NO_AGENT_INSTALLED)}</p> : null}
        {(rows ?? []).map((row) => (
          <div className="row" key={row.name}>
            <span className="row__label" id={`shared-memory-${row.name}`}>
              Reads your shared memory: {row.name}
              {row.role.length > 0 ? <span className="hint"> ({row.role})</span> : null}
            </span>
            <Switch needed="admin" checked={row.reads} labelledBy={`shared-memory-${row.name}`} onChange={(next) => (busy === null ? void turn(row.name, next) : undefined)} />
          </div>
        ))}
        {said.text.length > 0 ? <p className="hint" role={said.refused ? 'alert' : 'status'}>{said.text}</p> : null}
      </section>
    </PageActionScope>
  )
}
