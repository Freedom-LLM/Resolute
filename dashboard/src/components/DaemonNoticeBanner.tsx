import { useEffect, useState } from 'react'
import { reply, watch } from '../daemon'
import { useTimesReached } from '../reachable'
import { withCodeSpans } from './Markdown'

export default function DaemonNoticeBanner() {
  const reached = useTimesReached()
  const [notice, setNotice] = useState<string | null>(null)
  const [warnings, setWarnings] = useState<string[]>([])
  useEffect(() => watch(message => {
    if (message.type !== 'notice' || typeof message.session_id === 'string') return
    const said = message.message
    setNotice(typeof said === 'string' && said.length > 0 ? said : null)
  }), [])
  useEffect(() => {
    let dropped = false
    void reply({ type: 'update.status' }).then(answer => {
      if (dropped || answer === null || typeof answer !== 'object') return
      const said = (answer as { notice?: unknown }).notice
      if (typeof said === 'string' && said.length > 0) setNotice(said)
    }, () => {})
    void reply({ type: 'daemon.status' }).then(answer => {
      if (dropped) return
      const listed = (answer as { warnings?: unknown } | null)?.warnings
      setWarnings(Array.isArray(listed) ? listed.filter((said): said is string => typeof said === 'string' && said.length > 0) : [])
    }, () => {})
    return () => { dropped = true }
  }, [reached])
  const standing = warnings.filter(said => said !== notice)
  if (notice === null && standing.length === 0) return null
  return <>
    {standing.map(said => <div key={said} className="newNetwork__row" role="alert">
      <p className="prov__note">{withCodeSpans(said)}</p>
      <button type="button" className="btn" onClick={() => setWarnings(held => held.filter(kept => kept !== said))}>Dismiss</button>
    </div>)}
    {notice === null ? null : <div className="newNetwork__row" role="status">
      <p className="prov__note">{notice}</p>
      <button type="button" className="btn" onClick={() => setNotice(null)}>Dismiss</button>
    </div>}
  </>
}

export function HeldOutBanner() {
  const reached = useTimesReached()
  const [held, setHeld] = useState<string[]>([])
  const [unread, setUnread] = useState<string | null>(null)
  useEffect(() => {
    let dropped = false
    reply({ type: 'daemon.status' }).then(answer => {
      if (dropped) return
      const listed = (answer as { held_out?: unknown } | null)?.held_out
      setUnread(null)
      setHeld(Array.isArray(listed) ? listed.filter((said): said is string => typeof said === 'string' && said.length > 0) : [])
    }, (err: unknown) => {
      if (!dropped) setUnread(err instanceof Error ? err.message : String(err))
    })
    return () => { dropped = true }
  }, [reached])
  if (unread !== null) {
    return <div className="newNetwork__row" role="status">
      <p className="prov__note">Held-out stores could not be read: {unread}</p>
    </div>
  }
  if (held.length === 0) return null
  return <div className="newNetwork__row" role="alert">
    {held.map(said => <p key={said} className="prov__note">{said}</p>)}
  </div>
}
