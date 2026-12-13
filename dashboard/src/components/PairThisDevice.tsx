import { useEffect, useState } from 'react'
import { DaemonError, askToPair, needsToPair, pairingApproved } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import CertificateFingerprint from './CertificateFingerprint'
import { readableName } from '../browserName'

export { readableName }

const ASK_EVERY_MS = 2000

export const NAME_LIMIT = 80

export const FILL_IN_TO_ASK = 'Enter a name for this device.'

export const APPROVE_ON_A_SIGNED_IN_DASHBOARD = 'Approve it on a dashboard that is already signed in: Settings → Devices → Approve a new device. Then this device asks for your user password.'

export default function PairThisDevice() {
  const [code, setCode] = useState('')
  const [pairing, setPairing] = useState('')
  const [said, setSaid] = useState('')
  const [asking, setAsking] = useState(false)
  const [name, setName] = useState(() => readableName(navigator.userAgent))
  const once = useSubmitOnce()

  useEffect(() => {
    if (pairing.length === 0) return
    let dropped = false
    const timer = window.setInterval(() => {
      pairingApproved(pairing)
        .then((approved) => {
          if (dropped) return
          if (!approved) {
            setSaid('')
            return
          }
          window.location.reload()
        })
        .catch((err: unknown) => {
          if (dropped) return
          if (err instanceof DaemonError && err.again) {
            setSaid(err.message)
            return
          }
          setPairing('')
          setCode('')
          setSaid(err instanceof Error ? err.message : String(err))
        })
    }, ASK_EVERY_MS)
    return () => {
      dropped = true
      window.clearInterval(timer)
    }
  }, [pairing])

  if (!needsToPair()) return null

  function ask() {
    setAsking(true)
    setSaid('')
    return Promise.resolve()
      .then(() => askToPair(name.trim()))
      .then((asked) => {
        setAsking(false)
        setCode(asked.code)
        setPairing(asked.pairing)
      })
      .catch((err: unknown) => {
        setAsking(false)
        setSaid(err instanceof Error ? err.message : String(err))
      })
  }

  const incomplete = name.trim().length === 0

  return (
    <section className="pair">
      <h2 className="pair__label">
        Or: pair this device <span className="pair__aside">(no link needed after pairing)</span>
      </h2>
      {code.length > 0 ? (
        <div className="pair__section">
          <p className="pair__row">
            <span className="pair__key">Code</span> <span className="pair__code">{code}</span>
          </p>
          <p className="pair__row">
            <span className="pair__key">Status</span> <span>Waiting for approval</span>
          </p>
          <p className="pair__note">{APPROVE_ON_A_SIGNED_IN_DASHBOARD}</p>
        </div>
      ) : (
        <div className="pair__section">
          <label className="verify__label" htmlFor="pair-name">
            Device name
          </label>
          <input
            id="pair-name"
            type="text"
            className="field"
            maxLength={NAME_LIMIT}
            autoComplete="off"
            spellCheck={false}
            value={name}
            readOnly={asking}
            onChange={(event) => setName(event.target.value)}
          />
          <div className="pair__ask">
            <button type="button" className="btn btn--save" disabled={asking || incomplete} onClick={once(ask)}>
              Request code
            </button>
            {incomplete && !asking ? <span className="pair__note">{FILL_IN_TO_ASK}</span> : null}
          </div>
          <p className="pair__note">{APPROVE_ON_A_SIGNED_IN_DASHBOARD}</p>
        </div>
      )}
      {said.length > 0 ? <p className="refused__body" role="alert">{said}</p> : null}
      <CertificateFingerprint />
    </section>
  )
}
