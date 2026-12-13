import { useEffect, useState } from 'react'
import { watch } from '../daemon'

export default function BackupNoticeBanner() {
  const [notice, setNotice] = useState<string | null>(null)
  useEffect(() => watch(message => {
    if (message.type !== 'backup.notice') return
    const notice = (message.status as { notice?: unknown } | null)?.notice
    setNotice(typeof notice === 'string' ? notice : null)
  }), [])
  if (notice === null) return null
  return <div className="newNetwork__row" role="alert">
    <p className="prov__note devices__refused">{notice}</p>
    <button type="button" className="btn" onClick={() => setNotice(null)}>Dismiss</button>
  </div>
}
