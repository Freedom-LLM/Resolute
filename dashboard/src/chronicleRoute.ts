export const CHRONICLE_ROUTE = '#chronicle/'

export type ChronicleRoute = { session: string; seq: number | null }

export function chronicleHref(session: string, seq?: number | null): string {
  return CHRONICLE_ROUTE + encodeURIComponent(session) + (typeof seq === 'number' ? '/' + seq : '')
}

export function chronicleRouteOf(given: string | undefined): ChronicleRoute | null {
  const hash = given ?? ''
  if (!hash.startsWith(CHRONICLE_ROUTE)) return null
  const [rawSession, rawSeq] = hash.slice(CHRONICLE_ROUTE.length).split('/')
  let session = ''
  try {
    session = decodeURIComponent(rawSession ?? '')
  } catch {
    return null
  }
  if (!/^[A-Za-z0-9_-]+$/.test(session)) return null
  const seq = rawSeq !== undefined && /^\d+$/.test(rawSeq) ? Number(rawSeq) : null
  return { session, seq }
}
