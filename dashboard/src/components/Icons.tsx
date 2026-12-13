type IconProps = { className?: string }

const base = {
  width: 18,
  height: 18,
  viewBox: '0 0 24 24',
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 1.6,
  strokeLinecap: 'round' as const,
  strokeLinejoin: 'round' as const,
  'aria-hidden': true,
  focusable: false,
}

export function PanelIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <line x1="10" y1="4" x2="10" y2="20" />
    </svg>
  )
}

export function SearchIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <circle cx="11" cy="11" r="7" />
      <line x1="16.5" y1="16.5" x2="21" y2="21" />
    </svg>
  )
}

export function PlusIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <line x1="12" y1="5" x2="12" y2="19" />
      <line x1="5" y1="12" x2="19" y2="12" />
    </svg>
  )
}

export function Lantern({ className }: IconProps) {
  return (
    <svg
      className={className}
      width={28}
      height={28}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.3}
      strokeLinejoin="round"
      strokeLinecap="round"
      aria-hidden
      focusable={false}
    >
      <path d="M9.7 4.1C9.7 1.7 14.3 1.7 14.3 4.1" />
      <path d="M7.6 6.9H16.4L14.6 4.1H9.4Z" />
      <path d="M8.3 6.9H15.7L16.1 17.5H7.9Z" />
      <path d="M7 20.1H17L16.1 17.5H7.9Z" />
      <defs>
        <filter
          id="lanternGlow"
          x="-600%"
          y="-500%"
          width="1300%"
          height="1100%"
          colorInterpolationFilters="sRGB"
        >
          <feDropShadow dx="0" dy="0" stdDeviation="1.6" floodOpacity="0.9" result="g1" />
          <feDropShadow in="g1" dx="0" dy="0" stdDeviation="4" floodOpacity="0.75" result="g2" />
          <feDropShadow in="g2" dx="0" dy="0" stdDeviation="7" floodOpacity="0.55" />
        </filter>
      </defs>
      <path
        className="lantern__flame"
        fill="currentColor"
        stroke="none"
        filter="url(#lanternGlow)"
        d="M12 9.3C13.3 11.2 14.2 12 14.2 13.3C14.2 14.8 13.2 15.8 12 15.8C10.8 15.8 9.8 14.8 9.8 13.3C9.8 12 10.7 11.2 12 9.3Z"
      />
    </svg>
  )
}

export function ClipIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M20.4 11.2l-8.9 8.9a5.5 5.5 0 0 1-7.8-7.8l9-9a3.7 3.7 0 0 1 5.2 5.2l-8.9 8.9a1.9 1.9 0 0 1-2.6-2.6l8.2-8.2" />
    </svg>
  )
}

export function ChronicleIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3z" />
      <line x1="9" y1="9" x2="15" y2="9" />
      <line x1="9" y1="13" x2="15" y2="13" />
    </svg>
  )
}

export function ProjectsIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M3.5 7.5a2 2 0 0 1 2-2h3.2l2 2.4h7.8a2 2 0 0 1 2 2v8.1a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
    </svg>
  )
}

export function PluginsIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <line x1="9" y1="2.8" x2="9" y2="7.5" />
      <line x1="15" y1="2.8" x2="15" y2="7.5" />
      <path d="M5.8 7.5h12.4v3.6a6.2 6.2 0 0 1-12.4 0z" />
      <line x1="12" y1="17.3" x2="12" y2="21.2" />
    </svg>
  )
}

export function SkillsIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M5 4.5h9.5a2 2 0 0 1 2 2V20H7a2 2 0 0 1-2-2z" />
      <line x1="8.5" y1="9" x2="13" y2="9" />
      <line x1="8.5" y1="12.5" x2="13" y2="12.5" />
      <path d="M16.5 8h2.5v12h-2.5" />
    </svg>
  )
}

export function CanaryIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <path d="M6 13.5c0-3.6 2.6-6.5 6-6.5 1.9 0 3.2 1 4 2.3l3.2 0.7-2.7 1.4c0.2 0.6 0.3 1.3 0.3 2.1 0 3.6-2.7 6.5-6.2 6.5-2.6 0-4.6-2.6-4.6-6.5z" />
      <circle cx="14.2" cy="10.4" r="0.6" />
      <line x1="9" y1="20" x2="8" y2="22" />
      <line x1="12" y1="20" x2="12" y2="22" />
    </svg>
  )
}

export function GearIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={17} height={17}>
      <path d="M10.71 5.22L10.26 2.86L13.74 2.86L13.29 5.22L15.88 6.29L17.23 4.31L19.69 6.77L17.71 8.12L18.78 10.71L21.14 10.26L21.14 13.74L18.78 13.29L17.71 15.88L19.69 17.23L17.23 19.69L15.88 17.71L13.29 18.78L13.74 21.14L10.26 21.14L10.71 18.78L8.12 17.71L6.77 19.69L4.31 17.23L6.29 15.88L5.22 13.29L2.86 13.74L2.86 10.26L5.22 10.71L6.29 8.12L4.31 6.77L6.77 4.31L8.12 6.29L10.71 5.22Z" />
      <circle cx="12" cy="12" r="3.1" />
    </svg>
  )
}

export function CloseIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={20} height={20}>
      <line x1="5.5" y1="5.5" x2="18.5" y2="18.5" />
      <line x1="18.5" y1="5.5" x2="5.5" y2="18.5" />
    </svg>
  )
}

export function ChevronIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={14} height={14}>
      <polyline points="6 9 12 15 18 9" />
    </svg>
  )
}

export function ThemeIcon({ className }: IconProps) {
  return (
    <svg
      className={className}
      width={17}
      height={17}
      viewBox="0 0 24 24"
      aria-hidden
      focusable={false}
    >
      <circle
        cx="12"
        cy="12"
        r="8.6"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.6}
      />
      <path d="M12 3.4A8.6 8.6 0 0 1 12 20.6Z" fill="currentColor" />
    </svg>
  )
}

export function SendIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <line x1="12" y1="19" x2="12" y2="5" />
      <polyline points="6 11 12 5 18 11" />
    </svg>
  )
}

export function HelpIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M9.6 9.4a2.5 2.5 0 0 1 4.8.9c0 1.7-2.4 2-2.4 3.4" />
      <line x1="12" y1="17" x2="12" y2="17" />
    </svg>
  )
}

export function StarsIcon({ className }: IconProps) {
  return (
    <svg
      className={className}
      width={18}
      height={18}
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden
      focusable={false}
    >
      <path d="M5.40 9.10L6.05 11.10L8.16 11.10L6.45 12.34L7.10 14.35L5.40 13.11L3.70 14.35L4.35 12.34L2.64 11.10L4.75 11.10ZM12.00 9.10L12.65 11.10L14.76 11.10L13.05 12.34L13.70 14.35L12.00 13.11L10.30 14.35L10.95 12.34L9.24 11.10L11.35 11.10ZM18.60 9.10L19.25 11.10L21.36 11.10L19.65 12.34L20.30 14.35L18.60 13.11L16.90 14.35L17.55 12.34L15.84 11.10L17.95 11.10Z" />
    </svg>
  )
}

export function PinIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <path d="M9 3.5h6l-1.1 5.2 3.1 3.1H7l3.1-3.1z" />
      <line x1="12" y1="11.8" x2="12" y2="20.5" />
    </svg>
  )
}

export function RenameIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <path d="M4 20h4L19 9l-4-4L4 16z" />
      <line x1="14.5" y1="5.5" x2="18.5" y2="9.5" />
    </svg>
  )
}

export function LogIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <rect x="5" y="3.5" width="14" height="17" rx="2" />
      <line x1="8.5" y1="8.5" x2="15.5" y2="8.5" />
      <line x1="8.5" y1="12" x2="15.5" y2="12" />
      <line x1="8.5" y1="15.5" x2="13" y2="15.5" />
    </svg>
  )
}

export function StopIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <rect x="6.5" y="6.5" width="11" height="11" rx="2" />
    </svg>
  )
}

export function TrashIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={16} height={16}>
      <line x1="4.5" y1="6.5" x2="19.5" y2="6.5" />
      <path d="M9.5 6.5V4.5h5v2" />
      <path d="M6.5 6.5l1 13h9l1-13" />
    </svg>
  )
}

export function CheckIcon({ className }: IconProps) {
  return (
    <svg {...base} className={className} width={14} height={14}>
      <polyline points="5 12.5 10 17.5 19 7" />
    </svg>
  )
}
