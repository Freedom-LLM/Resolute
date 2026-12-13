import { createContext } from 'react'
const listeners = new Set<() => void>()

export function onPageLevelChanged(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function pageLevelChanged(): void {
  for (const listener of [...listeners]) listener()
}

export type PageLevel = 'read' | 'write' | 'admin'

let pairedDevice: string | null = null

export function notePairedDevice(device: string | null): void {
  pairedDevice = device
}

export function pageMay(level: PageLevel | null, needed: PageLevel): boolean {
  return level === 'admin' || (needed === 'read' && level !== null) || (needed === 'write' && level === 'write')
}

export function pageNeeds(level: PageLevel | null, needed: PageLevel): string | undefined {
  if (pageMay(level, needed)) return undefined
  const named = needed[0].toUpperCase() + needed.slice(1)
  const held = level === null ? '' : level[0].toUpperCase() + level.slice(1)
  return level === null
    ? `Requires ${named}. This page: level unknown.` + (needed === 'admin' ? ' Or run the resolute command on the machine.' : '')
    : `Requires ${named}. This ${pairedDevice !== null ? 'device' : 'page'}: ${held}. Every approved browser and phone has full access once it is unlocked: reload this page and enter your user password.` + (needed === 'admin' ? ' Or run the resolute command on the machine.' : '')
}

export const PageLevelContext = createContext<PageLevel | null | undefined>(undefined)
PageLevelContext.displayName = 'PageLevel'
