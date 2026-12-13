import { useEffect, useState } from 'react'
import { reply } from './daemon'
import { listIn } from './answered'
import { setOperatorZone, zoneTheBrowserReads } from './components/schedule'
import { useTimesReached } from './reachable'

export const OPERATOR_ZONE_KEY = 'operator.time_zone'

export type OperatorZoneRead = { zone: string; inEffect: string }

export async function readOperatorZone(): Promise<OperatorZoneRead> {
  const data = await reply({ type: 'settings', keys: [OPERATOR_ZONE_KEY] })
  const row = listIn(data, 'settings', 'settings').find((one) => (one as { key?: unknown }).key === OPERATOR_ZONE_KEY) as { value?: unknown; in_effect?: unknown } | undefined
  const text = (value: unknown) => (typeof value === 'string' ? value.trim() : '')
  return { zone: text(row?.value), inEffect: text(row?.in_effect) }
}

export const ZONE_UNREAD_SAID = "The time zone could not be read from Resolute, so the calendar shows this browser's zone and saves nothing until it is read."

export function useOperatorZone(): { zone: string; inEffect: string; read: boolean; failed: boolean } {
  const reached = useTimesReached()
  const [held, setHeld] = useState<{ zone: string; inEffect: string; read: boolean; failed: boolean }>({ zone: '', inEffect: '', read: false, failed: false })
  useEffect(() => {
    let dropped = false
    readOperatorZone().then(
      ({ zone, inEffect }) => {
        if (dropped) return
        setOperatorZone(zoneTheBrowserReads(inEffect) || zoneTheBrowserReads(zone))
        setHeld({ zone, inEffect, read: true, failed: false })
      },
      () => {
        if (!dropped) setHeld((was) => ({ ...was, read: true, failed: true }))
      },
    )
    return () => {
      dropped = true
    }
  }, [reached])
  return held
}
