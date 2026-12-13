import { PageActionButton, PageActionScope } from './PageActions'
import { useEffect, useState } from 'react'
import { devices, thisDevice, watch } from '../daemon'
import type { ServerMessage } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { LOCKED_DOWN_SAID } from './SettingsDevices'

export type Seen = { device: string; label: string; network: string }

export function asSeen(message: ServerMessage): Seen | null {
  const device = typeof message.device === 'string' ? message.device : ''
  const network = typeof message.network === 'string' ? message.network : ''
  if (device.length === 0 || network.length === 0) return null
  return { device, label: typeof message.label === 'string' && message.label.length > 0 ? message.label : 'A paired device', network }
}

export function seenSaying(seen: Seen): string {
  return seen.label + ' signed in from a new network: ' + seen.network + '. Not you? Lock down.'
}

const same = (one: Seen, two: Seen) => one.device === two.device && one.network === two.network

export default function NewNetworkAlert() {
  const [seen, setSeen] = useState<Seen[]>([])
  const [told, setTold] = useState<{ text: string; refused: boolean } | null>(null)
  const [busy, setBusy] = useState(false)
  const once = useSubmitOnce()

  useEffect(
    () =>
      watch((message: ServerMessage) => {
        if (message.type !== 'device.seen') return
        const held = asSeen(message)
        if (held === null || held.device === thisDevice()) return
        setSeen((current) => (current.some((one) => same(one, held)) ? current : [...current, held]))
      }),
    [],
  )

  if (seen.length === 0 && told === null) return null

  const dismiss = (gone: Seen) => setSeen((current) => current.filter((one) => !same(one, gone)))

  return (
    <PageActionScope needed="read"><div className="newNetwork" aria-label="A device on a new network">
      {seen.map((one) => (
        <div className="prov__line newNetwork__row" role="alert" key={one.device + ' ' + one.network}>
          <p className="prov__note devices__refused">{seenSaying(one)}</p>
          <PageActionButton
            type="button"
            className="btn btn--danger"
            disabled={busy}
            onClick={once(() => {
              setBusy(true)
              return devices({ action: 'lockdown' })
                .then(
                  (answer) => {
                    if (answer.locked_down === true) {
                      setSeen([])
                      setTold({ text: LOCKED_DOWN_SAID, refused: false })
                    } else {
                      setTold({ text: 'Lockdown not confirmed.', refused: true })
                    }
                  },
                  (err: unknown) => setTold({ text: err instanceof Error ? err.message : String(err), refused: true }),
                )
                .finally(() => setBusy(false))
            })}
          >
            Lock down
          </PageActionButton>
          <button type="button" className="btn" disabled={busy} onClick={() => dismiss(one)}>
            Dismiss
          </button>
        </div>
      ))}
      {told !== null ? (
        <div className="prov__line newNetwork__row">
          <p className={told.refused ? 'prov__note devices__refused' : 'prov__note'} role={told.refused ? 'alert' : 'status'}>
            {told.text}
          </p>
          <button type="button" className="btn" onClick={() => setTold(null)}>
            Dismiss
          </button>
        </div>
      ) : null}
    </div></PageActionScope>
  )
}
