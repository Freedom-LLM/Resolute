import type { ReactNode } from 'react'

export function PageFrame({
  label,
  stat,
  statSaid,
  heading,
  line,
  stripe = true,
  actions,
  children,
}: {
  label: string
  stat?: string
  statSaid?: string
  heading: string
  line?: ReactNode
  stripe?: boolean
  actions?: ReactNode
  children?: ReactNode
}) {
  return (
    <div className={children === undefined || children === null ? 'pg pg--bare' : 'pg'}>
      {stripe ? <div className="pg-stripe" aria-hidden /> : null}
      <section className={['pg-hero', stat === undefined ? 'pg-hero--plain' : '', actions === undefined || actions === null ? '' : 'pg-hero--acts'].filter((name) => name.length > 0).join(' ')} aria-label={label}>
        {stat === undefined ? null : (
          <div className="pg-stat">
            <b>{stat}</b>
            <small>{statSaid}</small>
          </div>
        )}
        <div className="pg-hero__words">
          <h3 className="pg-heading">{heading}</h3>
          {line !== undefined && line !== null ? <p className="pg-line">{line}</p> : null}
        </div>
        {actions === undefined || actions === null ? null : <div className="pg-hero__actions">{actions}</div>}
      </section>
      {children}
    </div>
  )
}

export function PageGlow() {
  return (
    <div className="pp-orbs" aria-hidden>
      <i />
      <i />
      <i />
    </div>
  )
}

export function PageCard({
  title,
  aside,
  action,
  children,
}: {
  title: string
  aside?: ReactNode
  action?: ReactNode
  children?: ReactNode
}) {
  return (
    <section className="pg-card" aria-label={title}>
      <h2 className="pg-title">
        {title}
        {aside !== undefined && aside !== null ? <small>{aside}</small> : null}
        {action !== undefined && action !== null ? <span className="pg-title__action">{action}</span> : null}
      </h2>
      {children}
    </section>
  )
}

export function PageEmpty({ children, action }: { children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="pg-empty">
      {children}
      {action !== undefined && action !== null ? <div className="pg-empty__action">{action}</div> : null}
    </div>
  )
}

export function counted(count: number | null): string {
  return count === null ? '…' : count.toLocaleString()
}
