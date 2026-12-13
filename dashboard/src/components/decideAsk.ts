import { useContext, useEffect, useState } from 'react'
import { devices, ok } from '../daemon'
import { useTimesReached } from '../reachable'
import { notePairedDevice, onPageLevelChanged, PageLevelContext, type PageLevel } from './pageLevel'

export function useServerPageLevel(active = true): PageLevel | null {
  const reached = useTimesReached()
  const [heldLevel, setHeldLevel] = useState<{ value: PageLevel | null; reached: number; changed: number } | null>(null)
  const [changed, setChanged] = useState(0)
  useEffect(() => active ? onPageLevelChanged(() => setChanged((seen) => seen + 1)) : undefined, [active])
  useEffect(() => {
    if (!active) return
    let dropped = false
    Promise.resolve()
      .then(() => devices({ action: 'list' }))
      .then(
        (held) => {
          const page = held !== null && typeof held === 'object' && held.this_page !== null && typeof held.this_page === 'object' ? (held.this_page as Record<string, unknown>) : {}
          if (dropped) return
          notePairedDevice(typeof page.device === 'string' && page.device.length > 0 && page.locked_to_write !== true ? page.device : null)
          setHeldLevel({ value: page.level === 'read' || page.level === 'write' || page.level === 'admin' ? page.level : null, reached, changed })
        },
        () => {
          if (!dropped) setHeldLevel({ value: null, reached, changed })
        },
      )
    return () => {
      dropped = true
    }
  }, [active, reached, changed])
  return heldLevel !== null && heldLevel.changed === changed ? heldLevel.value : null
}

export function usePageLevel(): PageLevel | null {
  const context = useContext(PageLevelContext)
  const outside = useServerPageLevel(context === undefined)
  return context === undefined ? outside : context
}

export function usePageGrantsForTheSession(): boolean {
  return usePageLevel() === 'admin'
}

export function decideTheAsk(session: string, callId: string, answer: string, typed: string, _kind: string): Promise<void> {
  return ok({ type: 'perm.decide', session_id: session, call_id: callId, answer, typed })
}
