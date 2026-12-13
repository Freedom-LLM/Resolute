export const DONE_BUT_NOT_REREAD =
  'Done; the list could not be read again and may be out of date'

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

export function carried(
  work: Promise<unknown>,
  reload: () => Promise<unknown>,
  setFailed: (why: string | null) => void,
  setReadFailed: (why: string | null) => void,
): Promise<boolean> {
  return work.then(
    () =>
      reload().then(
        () => {
          setFailed(null)
          setReadFailed(null)
          return true
        },
        (err: unknown) => {
          setFailed(null)
          setReadFailed(DONE_BUT_NOT_REREAD + ': ' + said(err))
          return true
        },
      ),
    (err: unknown) => {
      setFailed(said(err))
      return false
    },
  )
}
