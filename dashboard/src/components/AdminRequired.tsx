import { usePageLevel } from './decideAsk'
import { pageMay } from './pageLevel'

export const FULL_ACCESS_NEEDED = 'Every approved browser and phone has full access once it is unlocked with your user password. Reload this page and enter it.'

export const ON_THE_MACHINE = 'Or, in a terminal on the machine:'

export default function AdminRequired({ command }: { command: string }) {
  const level = usePageLevel()
  if (level === null || pageMay(level, 'admin')) return null
  const shown = level[0].toUpperCase() + level.slice(1)
  return (
    <section className="adminRequired" aria-label="Full access needed">
      <h5 className="signin__alert">⚠ Full access needed</h5>
      <p className="pair__row">
        <span className="pair__key">This page</span> <span>{shown}</span>
      </p>
      <p className="pair__note">{FULL_ACCESS_NEEDED}</p>
      <p className="pair__key">{ON_THE_MACHINE}</p>
      <pre className="pair__command">
        <code>{command}</code>
      </pre>
    </section>
  )
}
