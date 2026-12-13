import { PageActionScope } from './PageActions'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { PromptGlyph } from './PromptIcons'
import { tileStyle } from './PromptColors'
import Switch from './Switch'
import AutomationEditor from './AutomationEditor'
import MagneticCard from './MagneticCard'
import { PlusIcon } from './Icons'
import { formatWhen, formatWhenIn, untilText } from './schedule'
import { store } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { useSubmitOnce } from '../submitOnce'
import { carried } from '../carry'
import { saidUnderneath, underneath } from '../underneath'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'
import { plural } from '../plural'

function lowerFirst(said: string): string {
  return said.charAt(0).toLowerCase() + said.slice(1)
}

export type Automation = {
  id: number
  name: string
  icon: string
  description: string
  cron: string
  reading: string
  nextFires: number[]
  zone?: string
  instructions: string
  color: string
  mode: string
  notify: string
  destination: string
  enabled: boolean
  version?: string
}

export function asAutomation(raw: unknown): Automation {
  const row = raw as Record<string, unknown>
  const fires = Array.isArray(row.next_fires) ? row.next_fires : []
  return {
    id: Number(row.id ?? 0),
    name: String(row.name ?? ''),
    icon: String(row.icon ?? ''),
    description: String(row.description ?? ''),
    cron: String(row.cron ?? ''),
    reading: String(row.reading ?? ''),
    nextFires: fires.map((at) => Number(at)),
    zone: typeof row.zone === 'string' && row.zone.length > 0 ? row.zone : undefined,
    instructions: String(row.instructions ?? ''),
    color: String(row.color ?? ''),
    mode: String(row.mode ?? ''),
    notify: String(row.delivery ?? 'dashboard'),
    destination: String(row.destination ?? ''),
    enabled: row.enabled === true,
    version: row.version === undefined ? undefined : String(row.version),
  }
}

export const RUNS_SHOWN = 50

export type Run = {
  id: number
  automationId: number
  removed: boolean
  name: string
  at: string
  status: string
  took: string
  detail: string
  written: string
  test: boolean
}

const RUN_DOT: Record<string, string> = {
  delivered: 'dot dot--ok',
  started: 'dot dot--running',
  parked: 'dot dot--parked',
  failed: 'dot dot--failed',
}

function runDot(status: string): string {
  return RUN_DOT[status] ?? 'dot'
}

const RUN_WORDS: Record<string, string> = { parked: 'stopped on a question' }

function runSaid(status: string): string {
  return RUN_WORDS[status.toLowerCase()] ?? status.toLowerCase()
}

function lastRunOf(runs: Run[], automationId: number): Run | undefined {
  return runs.find((run) => run.automationId === automationId)
}

const TICK_MS = 15_000

type View = { mode: 'list' } | { mode: 'runs' } | { mode: 'edit'; item: Automation | null }

const A_SESSION = /^s_[0-9a-f]{8,}$/

export default function Automations({ onOpenSession }: { onOpenSession?: (id: string, ended: boolean) => unknown } = {}) {
  const [readItems, setItems] = useState<Automation[] | null>(null)
  const [readRuns, setRuns] = useState<Run[] | null>(null)
  const [olderRuns, setOlderRuns] = useState(false)
  const [removedSaid, setRemovedSaid] = useState('')
  const items = useMemo(() => readItems ?? [], [readItems])
  const runs = useMemo(() => readRuns ?? [], [readRuns])
  const [actionFailed, setFailed] = useState<string | null>(null)
  const [readFailed, setReadFailed] = useState<string | null>(null)
  const failed = actionFailed ?? readFailed
  const [view, setView] = useState<View>({ mode: 'list' })
  const viewRef = useRef(view)
  viewRef.current = view
  const leaveIfStill = (from: View) => {
    if (viewRef.current === from) setView({ mode: 'list' })
  }

  const [now, setNow] = useState(() => new Date())
  const onceSwitch = useSubmitOnce()
  const onceDelete = useSubmitOnce()

  const listing = useRef(0)
  const reload = useCallback(async () => {
    const mine = listing.current + 1
    listing.current = mine
    const listed = await store('automations', 'list')
    if (mine !== listing.current) return
    const rows = listIn(listed, 'automations', 'automations')
    setItems(rows.map(asAutomation))

    const held = await store('automations', 'runs', { limit: RUNS_SHOWN })
    if (mine !== listing.current) return
    const past = listIn(held, 'runs', 'runs')
    setOlderRuns(held.more === true)
    const named = new Map(rows.map((raw) => {
      const row = raw as Record<string, unknown>
      return [Number(row.id ?? 0), String(row.name ?? '')]
    }))
    setRuns(
      past.map((raw) => {
        const row = raw as Record<string, unknown>
        const started = Number(row.started_at ?? 0)
        const finished = Number(row.finished_at ?? 0)
        const automationId = Number(row.automation_id ?? 0)
        const known = named.get(automationId)
        return {
          id: Number(row.id ?? 0),
          automationId,
          removed: known === undefined,
          name: known ?? 'automation ' + automationId + ' (removed)',
          at: started > 0 ? formatWhen(new Date(started * 1000), new Date()) : '',
          status: String(row.state ?? ''),
          took: finished > started ? finished - started + 's' : '',
          detail: String(row.detail ?? ''),
          written: String(row.result_path ?? ''),
          test: row.was_test === true,
        }
      }),
    )
  }, [])

  const refresh = useCallback(
    () =>
      reload()
        .then(() => setReadFailed(null))
        .catch((err: unknown) => setReadFailed(err instanceof Error ? err.message : String(err))),
    [reload],
  )

  const reached = useTimesReached()
  const changed = useTimesChanged('automations')
  const carry = useCallback(
    (work: Promise<unknown>): Promise<boolean> => carried(work, reload, setFailed, setReadFailed),
    [reload],
  )

  useEffect(() => {
    void refresh()
  }, [refresh, reached, changed])

  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), TICK_MS)
    return () => window.clearInterval(timer)
  }, [])
  const readFor = useRef(0)
  useEffect(() => {
    if (readFor.current === now.getTime()) return
    const passed = items.some((item) => item.enabled && item.nextFires.some((at) => at * 1000 <= now.getTime()))
    if (!passed) return
    readFor.current = now.getTime()
    void refresh()
  }, [now, items, refresh, reached])

  const held = underneath(view.mode === 'edit' ? view.item : null, readItems)

  function save(value: Automation): Promise<void> {
    setRemovedSaid('')
    const fields = {
      name: value.name,
      description: value.description,
      icon: value.icon,
      color: value.color,
      enabled: value.enabled,
      cron: value.cron,
      instructions: value.instructions,
      delivery: value.notify,
      destination: value.destination,
      mode: value.mode,
    }
    const from = viewRef.current
    return carry(
      value.id > 0
        ? store('automations', 'update', { id: value.id, ...fields, ...(held.version === undefined ? {} : { version: held.version }) })
        : store('automations', 'create', fields),
    ).then((kept) => {
      if (kept) leaveIfStill(from)
    })
  }

  if (view.mode === 'edit') {
    return (
      <PageActionScope needed="admin"><AutomationEditor
        automation={view.item}
        refused={failed}
        notice={saidUnderneath('automation', held)}
        onSave={save}
        onCancel={() => setView({ mode: 'list' })}
        onDelete={(id) =>
          onceDelete(() => {
            setRemovedSaid('')
            const from = viewRef.current
            return carry(
              store('automations', 'delete', { id, ...(view.mode === 'edit' && view.item?.version !== undefined ? { version: view.item.version } : {}) }).then((data) => {
                const count = data.result_files_removed
                const where = data.results_directory
                setRemovedSaid(
                  typeof count === 'number' && typeof where === 'string'
                    ? `Automation removed, with ${count} result file${count === 1 ? '' : 's'} from ${where}.`
                    : 'Automation removed.',
                )
                return data
              }),
            ).then((kept) => {
              if (kept) leaveIfStill(from)
            })
          })()
        }
      /></PageActionScope>
    )
  }

  const running = readItems === null ? null : items.filter((item) => item.enabled).length
  const soonest = items
    .filter((item) => item.enabled && item.nextFires.length > 0)
    .reduce<Automation | null>((held, item) => (held === null || item.nextFires[0] < held.nextFires[0] ? item : held), null)

  return (
    <PageActionScope needed="admin"><PageFrame
      label="Automations at a glance"
      stripe={false}
      stat={counted(running)}
      statSaid="on a schedule"
      heading={soonest === null ? 'Automations' : `Next: ${soonest.name}`}
      line={soonest === null ? 'An automation starts a session on a schedule and keeps what it writes.' : `${formatWhenIn(new Date(soonest.nextFires[0] * 1000), now, soonest.zone)}, ${untilText(new Date(soonest.nextFires[0] * 1000), now)}`}
    ><PageCard title={view.mode === 'runs' ? 'Runs' : 'Automations'}><div className="autos">
      <div className="autos__bar">
        <div className="autos__tabs">
          <button
            type="button"
            className={view.mode === 'list' ? 'chip chip--on' : 'chip'}
            onClick={() => setView({ mode: 'list' })}
          >
            Automations
            {readItems === null ? null : <span className="chip__count">{items.length}</span>}
          </button>
          <button
            type="button"
            className={view.mode === 'runs' ? 'chip chip--on' : 'chip'}
            onClick={() => setView({ mode: 'runs' })}
          >
            Runs
            {readRuns === null ? null : (
              <span className="chip__count">
                {olderRuns ? 'latest ' + runs.length : runs.length}
              </span>
            )}
          </button>
        </div>

        <button
          type="button"
          className="btn btn--primary"
          onClick={() => setView({ mode: 'edit', item: null })}
        >
          <PlusIcon />
          <span>New automation</span>
        </button>
      </div>

      {view.mode === 'runs' ? (
        <div className="autos__scroll">
          {readRuns === null ? (
            <p className="library__empty">{failed ?? 'Reading the runs.'}</p>
          ) : runs.length === 0 ? (
            <p className="library__empty">
              No automation has run yet.
            </p>
          ) : null}
          <div className="runs">
            {runs.map((run) => (
              <div key={run.id} className="runRow">
                <span className={runDot(run.status)} aria-hidden />
                <span className={run.removed ? 'runRow__name runRow__name--removed' : 'runRow__name'}>{run.name}</span>
                <span className="runRow__status">{run.test ? runSaid(run.status) + ', test run' : runSaid(run.status)}</span>
                <span className="runRow__at">{run.at}</span>
                <span className="runRow__took">{run.took}</span>
                {A_SESSION.test(run.detail) ? (
                  onOpenSession ? (
                    <button type="button" className="btn btn--link runRow__detail" onClick={() => onOpenSession(run.detail, run.status === 'delivered' || run.status === 'failed')}>
                      Open session
                    </button>
                  ) : null
                ) : run.detail.length > 0 ? (
                  <span className="runRow__detail">{run.detail}</span>
                ) : null}
                {run.written.length > 0 ? <span className="runRow__detail">Written to {run.written}</span> : null}
              </div>
            ))}
          </div>
          {olderRuns ? (
            <p className="library__empty">
              Latest {plural(runs.length, 'run')}. More: <code>resolute automations runs --limit &lt;n&gt;</code>
            </p>
          ) : null}
        </div>
      ) : (
        <div className="autos__scroll">
          {removedSaid.length > 0 ? (
            <p className="library__empty" role="status">{removedSaid}</p>
          ) : null}
          {failed !== null && items.length > 0 ? (
            <p className="library__empty">{failed}</p>
          ) : null}
          {items.length === 0 && readItems === null && failed === null ? (
            <p className="library__empty">Reading the automations.</p>
          ) : items.length === 0 ? (
            <PageEmpty>
              <p className="library__empty">
                {failed ?? 'No automations yet.'}
              </p>
            </PageEmpty>
          ) : (
            <div className="autos__grid">
              {items.map((item) => {
                const next = item.nextFires[0]
                return (
                  <PageActionScope needed="admin"><MagneticCard
                    key={item.id}
                    className={item.enabled ? 'auto' : 'auto auto--off'}
                  >
                    <button
                      type="button"
                      className="auto__hit"
                      aria-label={'Edit ' + item.name}
                      onClick={() => setView({ mode: 'edit', item })}
                    />

                    <div className="auto__head">
                      <span className="auto__icon" style={tileStyle(item.color)}>
                        <PromptGlyph id={item.icon} size={20} />
                      </span>
                      <span className="auto__name" id={'automation-name-' + item.id}>{item.name}</span>
                      <Switch
                        checked={item.enabled}
                        onChange={(on) =>
                          onceSwitch(() => {
                            setRemovedSaid('')
                            return carry(store('automations', 'enable', { id: item.id, enabled: on }))
                          })()
                        }
                        labelledBy={'automation-name-' + item.id}
                      />
                    </div>

                    <p className="auto__desc">{item.description}</p>

                    <div className="auto__when">
                      <span className="auto__sched">{item.reading}</span>
                      {item.enabled && next ? (
                        <span className="auto__next">
                          Next {lowerFirst(formatWhenIn(new Date(next * 1000), now, item.zone))},{' '}
                          {untilText(new Date(next * 1000), now)}
                        </span>
                      ) : item.enabled ? (
                        <span className="auto__next auto__next--off">
                          No next run time; it will not run on its own
                        </span>
                      ) : (
                        <span className="auto__next auto__next--off">Paused</span>
                      )}
                    </div>

                    <div className="auto__foot">
                      {readRuns === null ? (
                        <span className="auto__last auto__last--none" />
                      ) : lastRunOf(runs, item.id) ? (
                        <span className="auto__last">
                          <span
                            className={runDot(lastRunOf(runs, item.id)?.status ?? '')}
                            aria-hidden
                          />
                          Last {runSaid(lastRunOf(runs, item.id)?.status ?? '')},{' '}
                          {lowerFirst(lastRunOf(runs, item.id)?.at ?? '')}
                        </span>
                      ) : olderRuns ? (
                        <span className="auto__last auto__last--none">
                          {`Not among the latest ${plural(runs.length, 'run')}`}
                        </span>
                      ) : (
                        <span className="auto__last auto__last--none">Never run</span>
                      )}
                      <span className="auto__open">Open</span>
                    </div>
                  </MagneticCard></PageActionScope>
                )
              })}
            </div>
          )}

        </div>
      )}
    </div></PageCard></PageFrame></PageActionScope>
  )
}
