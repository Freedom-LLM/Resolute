import type { SignInStanding } from '../daemon'
import { withCodeSpans } from './Markdown'

export const LINK_MINUTES = 10

export const HEADS: Record<'no-link' | 'spent-link', [string, string]> = {
  'no-link': ['Not signed in', 'This address needs a launch link.'],
  'spent-link': ['Link expired or already used', 'This address needs a new launch link.'],
}

export const OPEN_STEPS = [
  'Open a terminal on the machine running Resolute (SSH / PuTTY, or its own screen).',
  'Run:',
  'Copy the first address it prints, in full:',
  "Paste it into this browser's address bar.",
]

export const LINK_RULES = [
  `Expires ${LINK_MINUTES} minutes after it is printed.`,
  'Works once. After it is opened, it cannot be reused.',
  'Another browser: run `resolute dashboard` again for a new link.',
]

export default function SignInHelp({ standing, origin }: { standing: SignInStanding; origin: string }) {
  if (standing !== 'no-link' && standing !== 'spent-link') return null
  const [head, line] = HEADS[standing]
  return (
    <section className="pair__section pair__section--lead">
      <h2 className="signin__alert">⚠ {head}</h2>
      <p className="pair__row">{line}</p>
      <h3 className="pair__label">Open the dashboard</h3>
      <ol className="pair__steps">
        <li>{OPEN_STEPS[0]}</li>
        <li>
          {OPEN_STEPS[1]}
          <pre className="pair__command">
            <code>resolute dashboard</code>
          </pre>
        </li>
        <li>
          {OPEN_STEPS[2]}
          <pre className="pair__command">
            <code>{origin}/#t=…</code>
          </pre>
        </li>
        <li>{OPEN_STEPS[3]}</li>
      </ol>
      <h3 className="pair__label">Link rules</h3>
      <ul className="pair__steps">
        {LINK_RULES.map((rule) => (
          <li key={rule}>{withCodeSpans(rule)}</li>
        ))}
      </ul>
    </section>
  )
}
