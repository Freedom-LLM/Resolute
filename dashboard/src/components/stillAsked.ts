import { useEffect, useState } from 'react'
import { reply } from '../daemon'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'

const LOOK_AGAIN_MS = 5000

const WAITING_ON_A_PERMISSION = 'waiting_permission'

export type StillAsked = { asked: boolean; checked: boolean; row: Record<string, unknown> | null; failed: string | null }

export function useStillAsked(id: string): StillAsked {
  const reached = useTimesReached()
  const listed = useTimesChanged('sessions')
  const [looked, setLooked] = useState(0)
  const [held, setHeld] = useState<StillAsked & { id: string }>({ id, asked: true, checked: false, row: null, failed: null })

  useEffect(() => {
    const timer = window.setInterval(() => setLooked((seen) => seen + 1), LOOK_AGAIN_MS)
    return () => window.clearInterval(timer)
  }, [])

  useEffect(() => {
    let dropped = false
    setHeld((was) => was.id === id ? was : { id, asked: true, checked: false, row: null, failed: null })
    reply({ type: 'list', all: true })
      .then((data) => {
        if (dropped) return
        const rows = (data as { sessions?: unknown }).sessions
        const row = (Array.isArray(rows) ? rows : [])
          .map((raw) => raw as Record<string, unknown>)
          .find((one) => one.session_id === id)
        setHeld({ id, asked: row !== undefined && row.live === true && row.state === WAITING_ON_A_PERMISSION, checked: true, row: row ?? null, failed: null })
      })
      .catch((err: unknown) => {
        if (!dropped) setHeld((was) => ({ ...was, checked: false, failed: err instanceof Error ? err.message : String(err) }))
      })
    return () => {
      dropped = true
    }
  }, [id, reached, listed, looked])

  return held.id === id ? held : { asked: true, checked: false, row: null, failed: null }
}
