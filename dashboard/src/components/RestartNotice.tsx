import { useSyncExternalStore } from 'react'
import { onRestartWaits, restartNow, waitsForRestart } from './SettingsFields'
import type { Restart } from './SettingsFields'
import { withCodeSpans } from './Markdown'

export const RESTART_NOTICE = 'Saved. Takes effect when the daemon restarts.'

export const RESTARTS_SOON = 'Saved. The daemon restarts in a few seconds.'

export const RESTARTING = 'Restarting…'

function inWords(names: string[]): string {
  if (names.length <= 1) return names.join('')
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
}

export function restartSays(restart: Restart | null): string {
  if (restart === null) return RESTART_NOTICE
  if (restart.state === 'restarting') return RESTARTING
  if (restart.failed === true) return `Saved. The automatic restart did not happen: ${(restart.why ?? 'the daemon gave no reason').replace(/[.!?]*$/, '')}.`
  if (restart.state === 'scheduled') return RESTARTS_SOON
  const names = [...new Set(restart.waiting_for.map((one) => one.agent ?? one.session))]
  if (names.length === 1) return `Saved. The daemon restarts when ${names[0]} finishes its turn.`
  if (names.length > 1) return `Saved. The daemon restarts when ${inWords(names)} finish their turns.`
  if (restart.why !== undefined) return `Saved. The daemon restarts once this clears: ${restart.why.replace(/[.!?]*$/, '')}.`
  return 'Saved. The daemon restarts once nothing is in progress.'
}

export default function RestartNotice({ setting }: { setting: string }) {
  const waits = useSyncExternalStore(onRestartWaits, () => waitsForRestart(setting))
  const restart = useSyncExternalStore(onRestartWaits, restartNow)
  const said = restartSays(restart)
  return waits ? (
    <p className="hint hint--restart" role="status">
      {said.includes('`') ? withCodeSpans(said) : said}
    </p>
  ) : null
}
