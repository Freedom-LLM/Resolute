import { useEffect, useState } from 'react'
import { repliesSettled, watch, writtenHere } from './daemon'

export type Change = 'sessions' | 'prompts' | 'notes' | 'automations' | 'schedule' | 'settings' | 'plugins' | 'models' | 'agents' | 'skills' | 'modes'

function changeOf(type: string, store: unknown): string | null {
  if (type === 'store.changed') return String(store ?? '')
  if (type === 'settings.changed') return 'settings'
  if (type === 'sessions.changed') return 'sessions'
  return null
}

export const CHANGE_SPACING_MS = 1000

export function useTimesChanged(...kinds: Change[]): number {
  return useTimesHeard(false, kinds)
}

export function useTimesChangedElsewhere(...kinds: Change[]): number {
  return useTimesHeard(true, kinds)
}

function useTimesHeard(elsewhereOnly: boolean, kinds: Change[]): number {
  const [times, setTimes] = useState(0)
  const listened = kinds.join(' ')
  useEffect(() => {
    const wanted = listened.split(' ')
    let last = 0
    let timer: number | undefined
    const bump = () => {
      last = Date.now()
      timer = undefined
      setTimes((seen) => seen + 1)
    }
    let stopped = false
    const heard = () => {
      if (stopped || timer !== undefined) return
      const left = last + CHANGE_SPACING_MS - Date.now()
      if (left <= 0) bump()
      else timer = window.setTimeout(bump, left)
    }
    const stop = watch((message) => {
      const what = changeOf(message.type, message.store)
      if (what === null || !wanted.includes(what)) return
      const revision = typeof message.revision === 'string' ? message.revision : ''
      if (!elsewhereOnly || revision.length === 0) {
        heard()
        return
      }
      void repliesSettled().then(() => {
        if (!writtenHere(revision)) heard()
      })
    })
    return () => {
      stopped = true
      stop()
      if (timer !== undefined) window.clearTimeout(timer)
    }
  }, [listened, elsewhereOnly])
  return times
}
