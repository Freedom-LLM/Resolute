import { withCodeSpans } from './Markdown'

export type Connection = 'connected' | 'connecting' | 'restarting' | 'error'

export type Activity = 'idle' | 'working' | 'waiting'

type Light = Connection | 'working' | 'waiting'

const LABEL: Record<Light, string> = {
  connected: 'Connected',
  connecting: 'Connecting',
  restarting: 'Restarting',
  error: 'Disconnected',
  working: 'Working',
  waiting: 'Waiting for you',
}

export function lightFor(state: Connection, activity: Activity): Light {
  if (state !== 'connected' || activity === 'idle') return state
  return activity
}

export default function ConnectionStatus({
  state,
  activity = 'idle',
  why,
}: {
  state: Connection
  activity?: Activity
  why: string | null
}) {
  const light = lightFor(state, activity)
  const said = state === 'connected' ? null : why
  return (
    <span
      className={`status status--${light}`}
      data-connection={state}
      role="status"
      aria-live="polite"
      title={said ? said.replaceAll('`', '') : undefined}
    >
      <span className="status__mark" aria-hidden />
      <span className="status__label">
        {LABEL[light]}
        {said ? <span className="status__why">{withCodeSpans(said)}</span> : null}
      </span>
    </span>
  )
}
