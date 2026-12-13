import { useEffect, useState } from 'react'

let reached = 0
const watchers = new Set<(times: number) => void>()

export function reachedTheDaemon(): void {
  reached += 1
  for (const watcher of [...watchers]) watcher(reached)
}

export function timesReached(): number {
  return reached
}

export function useTimesReached(): number {
  const [times, setTimes] = useState(timesReached)
  useEffect(() => {
    watchers.add(setTimes)
    setTimes(timesReached())
    return () => {
      watchers.delete(setTimes)
    }
  }, [])
  return times
}
