export type Underneath = { version: string | undefined; moved: 'changed' | 'gone' | null }

export function underneath<T extends { id: number; version?: string }>(
  opened: T | null | undefined,
  read: T[] | null,
): Underneath {
  if (!opened || opened.id <= 0 || read === null) return { version: opened?.version, moved: null }
  const now = read.find((row) => row.id === opened.id)
  if (now === undefined) return { version: opened.version, moved: 'gone' }
  if (now.version !== opened.version) return { version: now.version, moved: 'changed' }
  return { version: opened.version, moved: null }
}

export function saidUnderneath(what: string, held: Underneath, gone?: string): string | null {
  if (held.moved === 'changed') {
    return `This ${what} was changed somewhere else while it was open here. What you typed is still on screen: Save writes it over that change, or Cancel and open the ${what} again to see it.`
  }
  if (held.moved === 'gone') {
    return gone ?? `This ${what} was deleted somewhere else while it was open here. What you typed is still on screen, and saving will not bring the ${what} back, so copy anything you want to keep.`
  }
  return null
}
