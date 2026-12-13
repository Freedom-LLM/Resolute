import { useEffect, useState } from 'react'
import { reply, watch } from '../daemon'
import { useTimesReached } from '../reachable'

type Gap = { after_seq: number; before_seq: number; missing: number }

export default function ChronicleGaps({ session }: { session: string }) {
  const reached = useTimesReached()
  const [changed, setChanged] = useState(0)
  const [gaps, setGaps] = useState<Gap[]>([])
  const [failed, setFailed] = useState('')
  useEffect(() => watch(message => {
    if (message.session_id === session && message.type === 'session.changed') setChanged(value => value + 1)
  }), [session])
  useEffect(() => {
    let dropped = false
    reply({ type: 'chronicle.steps', session_id: session, from_seq: 0, limit: 1, gaps: true }).then(data => {
      if (dropped) return
      setFailed('')
      const listed = (data as { gaps?: unknown } | null)?.gaps
      setGaps(Array.isArray(listed) ? listed.filter((gap): gap is Gap => gap !== null && typeof gap === 'object'
        && ['after_seq', 'before_seq', 'missing'].every(key => Number.isSafeInteger(gap[key]) && gap[key] >= 0)) : [])
    }).catch((why: unknown) => {
      if (!dropped) setFailed(why instanceof Error ? why.message : String(why))
    })
    return () => { dropped = true }
  }, [session, reached, changed])
  return <>
    {gaps.map(gap => <p key={`${gap.after_seq}:${gap.before_seq}`} className="hint chroniclePage__warning" role="alert">{`${gap.missing} event(s) between ${gap.after_seq} and ${gap.before_seq} are not in this log`}</p>)}
    {failed ? <p className="hint chroniclePage__warning" role="alert">Missing-event report could not be read: {failed}</p> : null}
  </>
}
