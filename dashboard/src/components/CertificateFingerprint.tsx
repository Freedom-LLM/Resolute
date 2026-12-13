import { useEffect, useState } from 'react'
import { certificateFingerprint } from '../daemon'
import { withCodeSpans } from './Markdown'

export const VERIFY_STEPS = [
  'Browser padlock → Certificate details → SHA-256.',
  'Compare with the fingerprint `resolute dashboard` or `resolute doctor` prints on the machine.',
  'Mismatch: close this page.',
]

export const NOT_PROOF = 'The value above is not proof of identity.'

export const CERTIFICATE_UNREAD =
  'Fingerprint unavailable. On the machine: `resolute dashboard` or `resolute doctor`. Error: '

export default function CertificateFingerprint({ steps = true }: { steps?: boolean }) {
  const [fingerprint, setFingerprint] = useState<string | null>(null)
  const [unread, setUnread] = useState('')

  useEffect(() => {
    let dropped = false
    certificateFingerprint()
      .then((held) => {
        if (!dropped) setFingerprint(held)
      })
      .catch((err: unknown) => {
        if (!dropped) setUnread(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [])

  if (unread.length > 0) {
    return (
      <p className="verify__label field--rejected" role="status">
        {withCodeSpans(CERTIFICATE_UNREAD + unread)}
      </p>
    )
  }
  if (fingerprint === null) return null
  return (
    <div className="pair__section">
      <h3 className="pair__label">Certificate</h3>
      <p className="pair__row">
        <span className="pair__key">SHA-256</span> <code className="fingerprint">{fingerprint}</code>
      </p>
      {steps ? (
        <>
          <p className="pair__key">Verify:</p>
          <ol className="pair__steps">
            {VERIFY_STEPS.map((step) => (
              <li key={step}>{withCodeSpans(step)}</li>
            ))}
          </ol>
          <p className="pair__note">{NOT_PROOF}</p>
        </>
      ) : null}
    </div>
  )
}
