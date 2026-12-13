import { useEffect, useState } from 'react'
import { useTimesReached } from '../reachable'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { PageActionButton } from './PageActions'
import Confirm from './Confirm'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'
import type { ReactNode } from 'react'

type Alert = { at: string; alert: string; value: string; seen: boolean }

type Canary = {
  id: string
  name: string
  sessionId: string
  job: string
  target: string
  rules: string[]
  state: string
  sessionLive: boolean
  stoppedBy: string
  reason: string
  lastSample: { at: string; metrics: string } | null
  alerts: Alert[]
}

export const ENDED_SAID = 'Session ended. Alerts reach no session.'

const STATE_SAID: Record<string, string> = {
  active: 'watching',
  ended: 'session ended',
  complete: 'complete',
  killed: 'stopped',
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : ''
}

function asCanary(raw: unknown): Canary {
  const row = raw as Record<string, unknown>
  const sample = row.last_sample as Record<string, unknown> | null | undefined
  const metrics = sample && typeof sample.metrics === 'object' && sample.metrics !== null ? (sample.metrics as Record<string, unknown>) : {}
  return {
    id: text(row.canary_id),
    name: text(row.name),
    sessionId: text(row.session_id),
    job: text(row.job),
    target: text(row.target),
    rules: Array.isArray(row.rules) ? row.rules.map(String) : [],
    state: text(row.state),
    sessionLive: row.session_live !== false,
    stoppedBy: text(row.stopped_by),
    reason: text(row.reason),
    lastSample: sample ? { at: text(sample.at), metrics: Object.entries(metrics).map(([name, value]) => name + '=' + String(value)).join(', ') } : null,
    alerts: (Array.isArray(row.alerts) ? row.alerts : []).map((held) => {
      const one = held as Record<string, unknown>
      return { at: text(one.at), alert: text(one.alert), value: text(one.alert_value), seen: one.seen === true }
    }),
  }
}

export default function Canaries({
  watching,
  onWatch,
}: {
  watching: string | null
  onWatch: (session: string) => Promise<unknown>
}) {
  const [canaries, setCanaries] = useState<Canary[] | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [said, setSaid] = useState<{ text: string; refused: boolean } | null>(null)
  const [asked, setAsked] = useState(0)
  const [leaving, setLeaving] = useState<{ canary: Canary; action: string } | null>(null)
  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    reply({ type: 'canaries' })
      .then((data) => {
        if (dropped) return
        setCanaries(listIn(data as { canaries?: unknown }, 'canaries', 'canaries').map(asCanary))
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setCanaries(null)
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, asked])

  const act = (canary: Canary, action: string) =>
    reply({ type: 'canary.act', canary_id: canary.id, action, ...(action === 'seen' ? { through: canary.alerts[canary.alerts.length - 1]?.at ?? '' } : {}) })
      .then((data) => setSaid({ text: text((data as { done?: unknown }).done), refused: false }))
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setAsked((n) => n + 1))

  const stop = (canary: Canary, action: string) => {
    if (canary.state === 'ended' || !canary.sessionLive) return act(canary, action)
    if (watching !== null && watching !== canary.sessionId) {
      setLeaving({ canary, action })
      return
    }
    return stopping(canary, action)
  }

  const stopping = (canary: Canary, action: string) => {
    const taken = watching === canary.sessionId
    return (taken ? Promise.resolve() : onWatch(canary.sessionId))
      .then(
        () =>
          reply({ type: 'canary.act', canary_id: canary.id, action }).then((data) =>
            setSaid({
              text: text((data as { done?: unknown }).done) + (taken ? '' : ' This page now watches session ' + canary.sessionId + ', as stopping it needs.'),
              refused: false,
            }),
          ),
        (err: unknown) => {
          setSaid({
            text: 'Session ' + canary.sessionId + ' could not be opened in this page, and a page has to watch it to stop it, so nothing was stopped: ' + (err instanceof Error ? err.message : String(err)),
            refused: true,
          })
        },
      )
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setAsked((n) => n + 1))
  }

  const outcome = said !== null ? <p className={said.refused ? 'hint hint--refused' : 'hint'} role="status">{said.text}</p> : null
  const active = canaries === null ? null : canaries.filter((canary) => canary.state === 'active').length
  const alerting = canaries === null ? null : canaries.filter((canary) => canary.alerts.some((alert) => !alert.seen)).length
  const frame = (content: ReactNode) => (
    <PageFrame
      label="Canaries at a glance"
      stripe={false}
      stat={counted(active)}
      statSaid="watching now"
      heading={alerting === null ? 'Canaries' : alerting === 0 ? 'Every alert seen' : `${alerting.toLocaleString()} with an alert not yet seen`}
      line="A canary watches background work for a session and raises an alert when a rule is met."
    >
      {content}
    </PageFrame>
  )
  if (failed !== null) return frame(<PageCard title="Canaries">{outcome}<p className="stub" role="alert">The canaries could not be listed: {failed}</p></PageCard>)
  if (canaries === null) return frame(<PageCard title="Canaries">{outcome}<p className="stub">Loading canaries.</p></PageCard>)
  if (canaries.length === 0) {
    return frame(
      <PageCard title="Canaries">
        {outcome}
        <PageEmpty>
          <p className="stub">No canaries.</p>
          <p className="hint">An agent sets one when it starts background work it should watch; they appear here while they run.</p>
        </PageEmpty>
      </PageCard>,
    )
  }

  return frame(
    <PageCard title="Canaries" aside={`${canaries.length.toLocaleString()} listed`}>
    <div className="plugs">
      {leaving !== null && watching !== null ? (
        <Confirm
          title="Leave this session?"
          body={'Stopping this ' + (leaving.action === 'stop_job' ? 'job' : 'canary') + ' opens session ' + leaving.canary.sessionId + ' and leaves session ' + watching + '.'}
          confirmLabel={'Open session ' + leaving.canary.sessionId + ' and stop'}
          keepLabel={'Stay on session ' + watching}
          onConfirm={() => {
            const held = leaving
            setLeaving(null)
            void stopping(held.canary, held.action)
          }}
          onKeep={() => setLeaving(null)}
        />
      ) : null}
      {outcome}
      {canaries.map((canary) => {
        const unseen = canary.alerts.filter((alert) => !alert.seen).length
        const watching = canary.state === 'active'
        return (
          <div key={canary.id} className={watching ? 'plugs__row' : 'plugs__row plugs__row--off'}>
            <div className="plugs__head">
              <span className={unseen > 0 ? 'dot dot--failed' : watching ? 'dot dot--ok' : 'dot'} aria-hidden />
              <span className="plugs__name">{canary.name}</span>
              <span className="plugs__state">{STATE_SAID[canary.state] ?? canary.state}</span>
            </div>
            <p className="plugs__desc">
              {canary.job.length > 0 ? 'Job ' + canary.job : 'Watching ' + canary.target} in session {canary.sessionId}
            </p>
            {canary.state === 'ended' ? <p className="plugs__why">{ENDED_SAID}</p> : null}
            {canary.state === 'killed' && canary.reason.length > 0 ? <p className="plugs__why">Stopped: {canary.reason}</p> : null}
            <p className="plugs__perms">Rules: {canary.rules.length > 0 ? canary.rules.join('; ') : 'none'}</p>
            <p className="plugs__perms">
              {canary.lastSample === null ? 'No sample yet.' : 'Last sample ' + canary.lastSample.at + (canary.lastSample.metrics.length > 0 ? ': ' + canary.lastSample.metrics : '')}
            </p>
            {canary.alerts.length > 0 ? (
              <ul className="plugs__tools">
                {[...canary.alerts].reverse().map((alert) => (
                  <li key={alert.at + alert.alert} className="chip">
                    {alert.at} {alert.alert} ({alert.value}){alert.seen ? '' : ', not yet seen'}
                  </li>
                ))}
              </ul>
            ) : null}
            <div className="plugs__tools">
              {unseen > 0 ? (
                <PageActionButton type="button" className="btn" onClick={() => act(canary, 'seen')}>
                  Mark seen
                </PageActionButton>
              ) : null}
              {watching || canary.state === 'ended' ? (
                <PageActionButton type="button" className="btn" onClick={() => stop(canary, 'stop')}>
                  Stop the canary
                </PageActionButton>
              ) : null}
              {watching && canary.job.length > 0 ? (
                <PageActionButton type="button" className="btn" onClick={() => stop(canary, 'stop_job')}>
                  Stop the job
                </PageActionButton>
              ) : null}
            </div>
          </div>
        )
      })}
    </div>
    </PageCard>,
  )
}

export type WaitingAlert = { canaryId: string; name: string; sessionId: string; job: string; at: string; alert: string; value: string; more: number; whatToDo: string }

export function waitingCanaryAlerts(answer: unknown): WaitingAlert[] {
  const listed = (answer as { waiting?: unknown } | null)?.waiting
  if (!Array.isArray(listed)) return []
  return listed
    .filter((item) => (item as { kind?: unknown }).kind === 'canary')
    .map((item) => {
      const one = item as Record<string, unknown>
      return {
        canaryId: text(one.canary_id),
        name: text(one.name),
        sessionId: text(one.session_id),
        job: text(one.job),
        at: text(one.at),
        alert: text(one.alert),
        value: text(one.alert_value),
        more: typeof one.more === 'number' ? one.more : 0,
        whatToDo: text(one.what_to_do),
      }
    })
}

export function CanaryAlertsWaiting({ open, onOpen }: { open: boolean; onOpen: () => void }) {
  const [alerts, setAlerts] = useState<WaitingAlert[]>([])
  const [unread, setUnread] = useState<string | null>(null)
  const reached = useTimesReached()
  useEffect(() => {
    if (open) return
    let dropped = false
    reply({ type: 'waiting' })
      .then((answer) => {
        if (dropped) return
        setUnread(null)
        setAlerts(waitingCanaryAlerts(answer))
      })
      .catch((err: unknown) => {
        if (!dropped) setUnread(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, open])
  if (open) return null
  if (unread !== null) {
    return (
      <p className="hint" role="alert">
        Canary alerts not read, may be out of date: {unread}
      </p>
    )
  }
  if (alerts.length === 0) return null
  return (
    <section className="elsewhere" role="status">
      {alerts.map((alert) => (
        <p key={alert.canaryId} className="hint">
          Canary {alert.name}
          {alert.job.length > 0 ? ' for job ' + alert.job : ''} in session {alert.sessionId} chirped at {alert.at}: {alert.alert} ({alert.value})
          {alert.more > 0 ? ', with ' + String(alert.more) + ' earlier alert(s) not yet seen' : ''}. {alert.whatToDo}
        </p>
      ))}
      <button type="button" className="btn" onClick={onOpen}>
        Open Canaries
      </button>
    </section>
  )
}
