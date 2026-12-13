import { useCallback, useRef } from 'react'

export function useSubmitOnce(): (work: () => unknown) => () => void {
  const inFlight = useRef(false)

  return useCallback((work: () => unknown) => {
    return () => {
      if (inFlight.current) return
      inFlight.current = true
      const release = () => {
        inFlight.current = false
      }
      let held: unknown
      try {
        held = work()
      } catch (err) {
        release()
        throw err
      }
      if (held !== null && typeof (held as Promise<unknown>)?.then === 'function') {
        void (held as Promise<unknown>).then(release, release)
      } else {
        window.setTimeout(release, 0)
      }
    }
  }, [])
}
