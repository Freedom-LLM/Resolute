import { useEffect, useState } from 'react'
import { call, reply, watch } from '../daemon'
import { useTimesReached } from '../reachable'
import { usePageLevel } from './decideAsk'
import { PageActionButton } from './PageActions'

export const WATCH_ONLY = 'This browser can only watch.'

const HELD_BY: Record<string, string> = {
  terminal: 'A terminal on this machine is in control of this session.',
  browser: 'Another browser is in control of this session.',
  program: 'A program on this machine is in control of this session.',
}

const HELD_BY_ANOTHER = 'Another client is in control of this session.'

export default function TakeControl({ session }: { session: string }) {
  const level = usePageLevel()
  const reached = useTimesReached()
  const [holder, setHolder] = useState<string | null>(null)
  const [refused, setRefused] = useState<string | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [taking, setTaking] = useState(false)
  const [moved, setMoved] = useState(0)
  const mayTake = level === 'write' || level === 'admin'

  useEffect(() => watch((message) => {
    if (message.type === 'notice' || (message.type === 'attached' && message.session_id === session)) setMoved((seen) => seen + 1)
  }), [session])

  useEffect(() => {
    if (!mayTake) return
    let dropped = false
    reply({ type: 'status', session_id: session }).then(
      (data) => {
        if (dropped) return
        setFailed(null)
        const held = (data as { in_control?: unknown } | null)?.in_control
        setHolder(typeof held === 'string' ? held : null)
      },
      (err: unknown) => {
        if (!dropped) {
          setHolder(null)
          setFailed('Who controls this session could not be read: ' + (err instanceof Error ? err.message : String(err)))
        }
      },
    )
    return () => {
      dropped = true
    }
  }, [session, mayTake, moved, reached])

  function take() {
    setTaking(true)
    setRefused(null)
    return call({ type: 'control.take', session_id: session })
      .then((answered) => {
        const no = answered.find((one) => one.type === 'error')
        if (no !== undefined) setRefused(String(no.message ?? ''))
      })
      .catch((err: unknown) => setRefused(err instanceof Error ? err.message : String(err)))
      .finally(() => setTaking(false))
  }

  if (level === null) return null
  if (!mayTake) {
    return (
      <p className="hint takeControl__line" role="status">
        {WATCH_ONLY}
      </p>
    )
  }
  if (failed !== null) return <p className="hint takeControl__line" role="status">{failed}</p>
  if (holder === null) return null
  return (
    <div className="takeControl" role="status">
      <p className="hint takeControl__line">{HELD_BY[holder] ?? HELD_BY_ANOTHER}</p>
      <PageActionButton type="button" className="btn" disabled={taking} onClick={take}>
        Take control
      </PageActionButton>
      {refused === null ? null : <p className="hint takeControl__refused">{refused}</p>}
    </div>
  )
}
