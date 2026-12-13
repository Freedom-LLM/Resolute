import { plural } from '../plural'

export const LONG_ENOUGH = (shortest: number) => `At least ${plural(shortest, 'character')}`

export const BOTH_MATCH = 'Both passwords match'

export type PasswordChecks = { longEnough: boolean; bothMatch: boolean; met: boolean }

export function passwordChecks(password: string, again: string, shortest: number): PasswordChecks {
  const longEnough = [...password].length >= shortest
  const bothMatch = again.length > 0 && again === password
  return { longEnough, bothMatch, met: longEnough && bothMatch }
}

function Requirement({ met, text }: { met: boolean; text: string }) {
  return (
    <li className={met ? 'passwordCheck__row passwordCheck__row--met' : 'passwordCheck__row'} data-met={met ? 'yes' : 'no'}>
      <span className="passwordCheck__mark" aria-hidden>
        {met ? '✓' : '✗'}
      </span>
      <span className="passwordCheck__text">{text}</span>
      <span className="srOnly">{met ? ' (met)' : ' (not met yet)'}</span>
    </li>
  )
}

export default function PasswordChecklist({ checks, shortest }: { checks: PasswordChecks; shortest: number }) {
  return (
    <ul className="passwordCheck" aria-label="Password requirements" aria-live="polite">
      <Requirement met={checks.longEnough} text={LONG_ENOUGH(shortest)} />
      <Requirement met={checks.bothMatch} text={BOTH_MATCH} />
    </ul>
  )
}
