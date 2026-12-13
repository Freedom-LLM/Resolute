type IconProps = { className?: string }

const base = {
  width: 17,
  height: 17,
  viewBox: '0 0 24 24',
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 1.6,
  strokeLinecap: 'round' as const,
  strokeLinejoin: 'round' as const,
  'aria-hidden': true,
  focusable: false,
}

export function BoldIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M7 5h5.5a3.5 3.5 0 0 1 0 7H7z" />
      <path d="M7 12h6.5a3.5 3.5 0 0 1 0 7H7z" />
    </svg>
  )
}

export function ItalicIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M15 5h-5" />
      <path d="M14 19H9" />
      <path d="M13.5 5l-3 14" />
    </svg>
  )
}

export function StrikeIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M5 12h14" />
      <path d="M8 8.5A3.5 3.5 0 0 1 11.5 5h2A3.5 3.5 0 0 1 17 8.5" />
      <path d="M16 15.5A3.5 3.5 0 0 1 12.5 19h-2A3.5 3.5 0 0 1 7 15.5" />
    </svg>
  )
}

export function InlineCodeIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M9 8l-4 4 4 4" />
      <path d="M15 8l4 4-4 4" />
    </svg>
  )
}

export function LinkIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M10.5 13.5a3.5 3.5 0 0 0 5 0l3-3a3.5 3.5 0 0 0-5-5l-1 1" />
      <path d="M13.5 10.5a3.5 3.5 0 0 0-5 0l-3 3a3.5 3.5 0 0 0 5 5l1-1" />
    </svg>
  )
}

export function QuoteBlockIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M5 5v14" />
      <path d="M10 8h9" />
      <path d="M10 12h9" />
      <path d="M10 16h6" />
    </svg>
  )
}

export function BulletListIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M4.5 7h.01" />
      <path d="M4.5 12h.01" />
      <path d="M4.5 17h.01" />
      <path d="M9 7h11" />
      <path d="M9 12h11" />
      <path d="M9 17h11" />
    </svg>
  )
}

export function NumberListIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M9 7h11" />
      <path d="M9 12h11" />
      <path d="M9 17h11" />
      <path d="M3.6 5.8l1.2-.8v4" />
      <path d="M3.4 15.4a1.2 1.2 0 0 1 2.2.6c0 .9-2.2 1.5-2.2 2.6h2.4" />
    </svg>
  )
}

export function TaskListIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M11 7h9" />
      <path d="M11 17h9" />
      <rect x="3" y="4" width="6" height="6" rx="1.5" />
      <rect x="3" y="14" width="6" height="6" rx="1.5" />
      <path d="M4.6 7l1.2 1.2 2.2-2.4" />
    </svg>
  )
}

export function CodeBlockIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <path d="M9.5 10l-2 2 2 2" />
      <path d="M14.5 10l2 2-2 2" />
    </svg>
  )
}

export function RuleIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M4 12h16" />
      <path d="M6 7h12" />
      <path d="M6 17h12" />
    </svg>
  )
}

export function TableIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <path d="M3 10h18" />
      <path d="M10 10v9" />
    </svg>
  )
}
