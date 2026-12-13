import { useEffect, useRef, useState } from 'react'
import { offeredFile } from '../daemon'
import { PageActionButton } from './PageActions'
import { markedHidden } from '../hiddenMarks'
import { plural } from '../plural'

export type Offer = {
  id: string
  name: string
  mediaType: string
  bytes: number
  caption: string
}

export const PREVIEW_MOST_BYTES = 64 * 1024 * 1024

const PLAYABLE_VIDEO = ['video/mp4', 'video/webm', 'video/ogg']

export function shownAs(offer: Offer): 'image' | 'audio' | 'video' | 'file' {
  if (offer.bytes > PREVIEW_MOST_BYTES) return 'file'
  if (offer.mediaType.startsWith('image/') && offer.mediaType !== 'image/svg+xml') return 'image'
  if (offer.mediaType.startsWith('audio/')) return 'audio'
  if (PLAYABLE_VIDEO.includes(offer.mediaType)) return 'video'
  return 'file'
}

export function sizeOf(bytes: number): string {
  if (bytes < 1024) return plural(bytes, 'byte')
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`
}

const SAVED_AS = 'application/octet-stream'

export function typeOf(blob: Blob): string {
  return (blob.type ?? '').split(';')[0].trim().toLowerCase()
}

export function offerIn(payload: Record<string, unknown>): Offer | null {
  const id = typeof payload.offer_id === 'string' ? payload.offer_id : ''
  const name = typeof payload.name === 'string' ? payload.name : ''
  if (id.length === 0 || name.length === 0) return null
  return {
    id,
    name,
    mediaType: typeof payload.media_type === 'string' ? payload.media_type.toLowerCase() : '',
    bytes: typeof payload.bytes === 'number' ? payload.bytes : 0,
    caption: typeof payload.caption === 'string' ? payload.caption : '',
  }
}

export default function FileOffer({ session, offer }: { session: string; offer: Offer }) {
  const kind = shownAs(offer)
  const [url, setUrl] = useState<string | null>(null)
  const [failed, setFailed] = useState('')
  const made = useRef<string | null>(null)
  const fetched = useRef<Blob | null>(null)

  useEffect(() => {
    if (kind === 'file') return
    let dropped = false
    offeredFile(session, offer.id)
      .then((blob) => {
        if (dropped) return
        if (typeOf(blob) !== offer.mediaType) {
          setFailed(`Not shown: the daemon handed over ${typeOf(blob) || 'a file of no type'} for a ${offer.mediaType} file. Download still saves it.`)
          return
        }
        fetched.current = blob
        made.current = URL.createObjectURL(blob)
        setUrl(made.current)
      })
      .catch((err: unknown) => {
        if (!dropped) setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
      if (made.current !== null) URL.revokeObjectURL(made.current)
      made.current = null
    }
  }, [session, offer.id, offer.mediaType, kind])

  function download() {
    const saveAs = (href: string) => {
      const link = document.createElement('a')
      link.href = href
      link.download = offer.name
      link.rel = 'noopener'
      document.body.appendChild(link)
      link.click()
      link.remove()
    }
    const keep = (blob: Blob) => {
      const href = URL.createObjectURL(new Blob([blob], { type: SAVED_AS }))
      saveAs(href)
      window.setTimeout(() => URL.revokeObjectURL(href), 60000)
    }
    if (fetched.current !== null) {
      keep(fetched.current)
      return
    }
    return offeredFile(session, offer.id)
      .then(keep)
      .catch((err: unknown) => setFailed(err instanceof Error ? err.message : String(err)))
  }

  return (
    <figure className={`offer offer--${kind}`}>
      {kind === 'image' && url !== null ? <img className="offer__image" src={url} alt={markedHidden(offer.caption || offer.name)} /> : null}
      {kind === 'audio' && url !== null ? <audio className="offer__audio" src={url} controls preload="metadata" /> : null}
      {kind === 'video' && url !== null ? <video className="offer__video" src={url} controls playsInline preload="metadata" /> : null}
      {kind !== 'file' && url === null && failed.length === 0 ? <p className="hint offer__loading">Loading {markedHidden(offer.name)}</p> : null}
      <figcaption className="offer__bar">
        <span className="offer__name">{markedHidden(offer.name)}</span>
        <span className="offer__size">{sizeOf(offer.bytes)}</span>
        <PageActionButton needed="read" type="button" className="btn offer__download" onClick={download}>
          Download
        </PageActionButton>
      </figcaption>
      {offer.caption.length > 0 ? <p className="offer__caption">{markedHidden(offer.caption)}</p> : null}
      {failed.length > 0 ? (
        <p className="hint offer__failed" role="status">
          {failed}
        </p>
      ) : null}
    </figure>
  )
}
