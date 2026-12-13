import { useEffect, useState } from 'react'
import { onNotRead } from '../daemon'

export default function DaemonDidNotRead() {
  const [told, setTold] = useState<string | null>(null)
  useEffect(() => onNotRead(setTold), [])
  if (told === null) return null
  return (
    <div className="hint daemonDidNotRead" role="status">
      <span>{told}</span>{' '}
      <button type="button" onClick={() => setTold(null)}>
        Dismiss
      </button>
    </div>
  )
}
