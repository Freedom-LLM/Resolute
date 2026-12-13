import type { ReactNode } from 'react'

export type PromptIconDef = {
  id: string
  label: string
  group: string
  art: ReactNode
}

export const ICON_GROUPS = [
  'Write',
  'Code',
  'Analyze',
  'Plan',
  'Communicate',
  'Transform',
]

export const PROMPT_ICONS: PromptIconDef[] = [
  { id: 'draft', label: 'Draft', group: 'Write', art: (<><path d="M4 20l1-4L16 5l3 3L8 19z" /><path d="M14 7l3 3" /></>) },
  { id: 'rewrite', label: 'Rewrite', group: 'Write', art: (<><path d="M5 12a7 7 0 0 1 12-4.9" /><path d="M17 3.5V7h-3.5" /><path d="M19 12a7 7 0 0 1-12 4.9" /><path d="M7 20.5V17h3.5" /></>) },
  { id: 'summarize', label: 'Summarize', group: 'Write', art: (<><path d="M4 5h16" /><path d="M4 9.5h16" /><path d="M4 14h7" /><path d="M14 14l3 3 3-3" /></>) },
  { id: 'expand', label: 'Expand', group: 'Write', art: (<><path d="M9 4H4v5" /><path d="M15 4h5v5" /><path d="M15 20h5v-5" /><path d="M9 20H4v-5" /></>) },
  { id: 'condense', label: 'Condense', group: 'Write', art: (<><path d="M4 9h5V4" /><path d="M20 9h-5V4" /><path d="M20 15h-5v5" /><path d="M4 15h5v5" /></>) },
  { id: 'outline', label: 'Outline', group: 'Write', art: (<><path d="M4 6h3" /><path d="M10 6h10" /><path d="M7 11h3" /><path d="M13 11h7" /><path d="M7 16h3" /><path d="M13 16h7" /></>) },
  { id: 'translate', label: 'Translate', group: 'Write', art: (<><path d="M4 6h8" /><path d="M8 6v2c0 3-1.8 5.6-4 7" /><path d="M5.5 11.5c1.5 2 3.4 3.4 5.5 4" /><path d="M13 20l4-9 4 9" /><path d="M14.4 17h5.2" /></>) },
  { id: 'proofread', label: 'Proofread', group: 'Write', art: (<><path d="M4 6h16" /><path d="M4 11h11" /><path d="M4 16h6" /><path d="M13.5 17.5l2.5 2.5 5-5" /></>) },
  { id: 'tone', label: 'Tone', group: 'Write', art: (<><path d="M7 4v5" /><path d="M7 13v7" /><circle cx="7" cy="11" r="2" /><path d="M17 4v9" /><path d="M17 17v3" /><circle cx="17" cy="15" r="2" /></>) },
  { id: 'headline', label: 'Headline', group: 'Write', art: (<><path d="M5 5h14" /><path d="M12 5v8" /><path d="M5 17h14" /><path d="M5 20h9" /></>) },
  { id: 'story', label: 'Story', group: 'Write', art: (<><path d="M12 7c-2-1.6-4.4-2-8-2v12c3.6 0 6 .4 8 2" /><path d="M12 7c2-1.6 4.4-2 8-2v12c-3.6 0-6 .4-8 2" /><path d="M12 7v12" /></>) },
  { id: 'quote', label: 'Quote', group: 'Write', art: (<><path d="M7 15c-1.7 0-3-1.3-3-3s1.3-3 3-3 3 1.3 3 3c0 3-1.5 5-4 6" /><path d="M17 15c-1.7 0-3-1.3-3-3s1.3-3 3-3 3 1.3 3 3c0 3-1.5 5-4 6" /></>) },

  { id: 'code', label: 'Code', group: 'Code', art: (<><path d="M9 7l-5 5 5 5" /><path d="M15 7l5 5-5 5" /></>) },
  { id: 'debug', label: 'Debug', group: 'Code', art: (<><rect x="7" y="8" width="10" height="11" rx="5" /><path d="M9 8V6.5a3 3 0 0 1 6 0V8" /><path d="M4 12h3" /><path d="M17 12h3" /><path d="M4.5 17.5L7 16" /><path d="M19.5 17.5L17 16" /><path d="M4.5 7.5L7 9" /><path d="M19.5 7.5L17 9" /></>) },
  { id: 'refactor', label: 'Refactor', group: 'Code', art: (<><path d="M8 4c-2.2 0-2 3-2 4s.2 4-2 4c2.2 0 2 3 2 4s-.2 4 2 4" /><path d="M16 4c2.2 0 2 3 2 4s-.2 4 2 4c-2.2 0-2 3-2 4s.2 4-2 4" /><path d="M10 12h4" /></>) },
  { id: 'test', label: 'Test', group: 'Code', art: (<><path d="M10 3v6.5L4.6 18A2 2 0 0 0 6.3 21h11.4a2 2 0 0 0 1.7-3L14 9.5V3" /><path d="M8.5 3h7" /><path d="M7.5 15h9" /></>) },
  { id: 'review', label: 'Review', group: 'Code', art: (<><path d="M5 5h10" /><path d="M5 9.5h7" /><path d="M5 14h5" /><circle cx="15.5" cy="15.5" r="4" /><path d="M18.5 18.5L21 21" /></>) },
  { id: 'commit', label: 'Commit', group: 'Code', art: (<><circle cx="12" cy="12" r="3.5" /><path d="M12 3v5.5" /><path d="M12 15.5V21" /></>) },
  { id: 'branch', label: 'Branch', group: 'Code', art: (<><circle cx="7" cy="6" r="2.5" /><circle cx="7" cy="18" r="2.5" /><circle cx="17" cy="9" r="2.5" /><path d="M7 8.5v7" /><path d="M17 11.5c0 3-4 3.5-7 4.5" /></>) },
  { id: 'terminal', label: 'Terminal', group: 'Code', art: (<><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M7 9l3 3-3 3" /><path d="M13 15h4" /></>) },
  { id: 'database', label: 'Database', group: 'Code', art: (<><ellipse cx="12" cy="6" rx="8" ry="3" /><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6" /><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3" /></>) },
  { id: 'api', label: 'API', group: 'Code', art: (<><path d="M9 3v5" /><path d="M15 3v5" /><path d="M6 8h12v3a6 6 0 0 1-12 0z" /><path d="M12 17v4" /></>) },
  { id: 'pattern', label: 'Pattern', group: 'Code', art: (<><path d="M7 5H4v14h3" /><path d="M17 5h3v14h-3" /><path d="M12 9v6" /><path d="M9.5 10.5l5 3" /><path d="M14.5 10.5l-5 3" /></>) },
  { id: 'docs', label: 'Docs', group: 'Code', art: (<><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5" /><path d="M8.5 13h7" /><path d="M8.5 17h5" /></>) },

  { id: 'research', label: 'Research', group: 'Analyze', art: (<><path d="M4 5.5A2.5 2.5 0 0 1 6.5 3H18v13H6.5A2.5 2.5 0 0 0 4 18.5z" /><path d="M4 18.5A2.5 2.5 0 0 0 6.5 21H18" /><circle cx="12" cy="9" r="3" /><path d="M14.2 11.2l2.3 2.3" /></>) },
  { id: 'compare', label: 'Compare', group: 'Analyze', art: (<><rect x="3" y="5" width="7" height="14" rx="1.5" /><rect x="14" y="5" width="7" height="14" rx="1.5" /><path d="M10.5 12h3" /></>) },
  { id: 'chart', label: 'Chart', group: 'Analyze', art: (<><path d="M4 20h16" /><path d="M7 20v-6" /><path d="M12 20V8" /><path d="M17 20v-9" /></>) },
  { id: 'trend', label: 'Trend', group: 'Analyze', art: (<><path d="M4 20h16" /><path d="M5 16l4.5-5 3.5 3L20 7" /><path d="M16 7h4v4" /></>) },
  { id: 'table', label: 'Table', group: 'Analyze', art: (<><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M3 10h18" /><path d="M9 10v10" /><path d="M15 10v10" /></>) },
  { id: 'calculate', label: 'Calculate', group: 'Analyze', art: (<><rect x="5" y="3" width="14" height="18" rx="2" /><path d="M8 7h8" /><path d="M9 12h1" /><path d="M14 12h1" /><path d="M9 16.5h1" /><path d="M14 16.5h1" /></>) },
  { id: 'extract', label: 'Extract', group: 'Analyze', art: (<><path d="M13 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h7" /><path d="M13 3v5h5" /><path d="M12 12h9" /><path d="M18 9l3 3-3 3" /></>) },
  { id: 'filter', label: 'Filter', group: 'Analyze', art: (<><path d="M4 5h16l-6.5 7.5V20l-3-2v-5.5z" /></>) },
  { id: 'sort', label: 'Sort', group: 'Analyze', art: (<><path d="M7 4v16" /><path d="M4 17l3 3 3-3" /><path d="M14 6h6" /><path d="M14 12h5" /><path d="M14 18h4" /></>) },
  { id: 'cite', label: 'Cite', group: 'Analyze', art: (<><path d="M6 3h12v18l-6-4.5L6 21z" /></>) },
  { id: 'verify', label: 'Verify', group: 'Analyze', art: (<><circle cx="11" cy="11" r="6.5" /><path d="M15.8 15.8L21 21" /><path d="M8.3 11l2 2 4-4" /></>) },
  { id: 'dataset', label: 'Dataset', group: 'Analyze', art: (<><path d="M12 3l9 5-9 5-9-5z" /><path d="M3 13l9 5 9-5" /></>) },

  { id: 'plan', label: 'Plan', group: 'Plan', art: (<><path d="M9 4L3 6.5v13L9 17l6 2.5 6-2.5v-13L15 6.5z" /><path d="M9 4v13" /><path d="M15 6.5v13" /></>) },
  { id: 'checklist', label: 'Checklist', group: 'Plan', art: (<><path d="M4 6.5l2 2 3-3" /><path d="M4 13l2 2 3-3" /><path d="M12 7h8" /><path d="M12 14h8" /><path d="M4 19.5h5" /><path d="M12 19.5h8" /></>) },
  { id: 'schedule', label: 'Schedule', group: 'Plan', art: (<><rect x="3" y="5" width="18" height="16" rx="2" /><path d="M3 10h18" /><path d="M8 3v4" /><path d="M16 3v4" /></>) },
  { id: 'milestone', label: 'Milestone', group: 'Plan', art: (<><path d="M6 21V4" /><path d="M6 5h11l-2.5 3.5L17 12H6" /></>) },
  { id: 'timer', label: 'Timer', group: 'Plan', art: (<><circle cx="12" cy="13.5" r="7.5" /><path d="M12 9.5v4l2.5 2" /><path d="M9.5 2.5h5" /><path d="M12 2.5V6" /></>) },
  { id: 'brainstorm', label: 'Brainstorm', group: 'Plan', art: (<><path d="M9 18h6" /><path d="M10 21h4" /><path d="M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2h5c0-.8.4-1.5 1-2A6 6 0 0 0 12 3z" /></>) },
  { id: 'decide', label: 'Decide', group: 'Plan', art: (<><path d="M5 8l-2 5h4z" /><path d="M19 8l2 5h-4z" /><path d="M5 8h14" /><path d="M12 5v15" /><path d="M8 20h8" /></>) },
  { id: 'prioritize', label: 'Prioritize', group: 'Plan', art: (<><path d="M8 6h12" /><path d="M8 12h9" /><path d="M8 18h6" /><path d="M4 19V6" /><path d="M2 8.5L4 6l2 2.5" /></>) },
  { id: 'estimate', label: 'Estimate', group: 'Plan', art: (<><path d="M4 18a8 8 0 1 1 16 0" /><path d="M12 18l4.5-5" /><circle cx="12" cy="18" r="1.2" /></>) },
  { id: 'workflow', label: 'Workflow', group: 'Plan', art: (<><rect x="3" y="4" width="6" height="5" rx="1.5" /><rect x="15" y="4" width="6" height="5" rx="1.5" /><rect x="9" y="15" width="6" height="5" rx="1.5" /><path d="M6 9v3h12V9" /><path d="M12 12v3" /></>) },
  { id: 'goal', label: 'Goal', group: 'Plan', art: (<><circle cx="12" cy="12" r="8" /><circle cx="12" cy="12" r="4.5" /><circle cx="12" cy="12" r="1.2" /></>) },
  { id: 'blocker', label: 'Blocker', group: 'Plan', art: (<><circle cx="12" cy="12" r="8.5" /><path d="M6 6l12 12" /></>) },

  { id: 'email', label: 'Email', group: 'Communicate', art: (<><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3.5 6.5l8.5 6 8.5-6" /></>) },
  { id: 'reply', label: 'Reply', group: 'Communicate', art: (<><path d="M9 7L4 12l5 5" /><path d="M4 12h9a7 7 0 0 1 7 7v1" /></>) },
  { id: 'message', label: 'Message', group: 'Communicate', art: (<><path d="M20 15a2 2 0 0 1-2 2H8l-4 4V6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2z" /></>) },
  { id: 'meeting', label: 'Meeting', group: 'Communicate', art: (<><circle cx="12" cy="8" r="3" /><path d="M6 20a6 6 0 0 1 12 0" /><circle cx="4.5" cy="11" r="2" /><circle cx="19.5" cy="11" r="2" /></>) },
  { id: 'call', label: 'Call', group: 'Communicate', art: (<><path d="M6 3h3l2 5-2.5 1.5a12 12 0 0 0 5 5L15 12l5 2v3a2 2 0 0 1-2.2 2A15.5 15.5 0 0 1 4 5.2 2 2 0 0 1 6 3z" /></>) },
  { id: 'present', label: 'Present', group: 'Communicate', art: (<><rect x="3" y="4" width="18" height="12" rx="2" /><path d="M12 16v3" /><path d="M8 21l4-2 4 2" /><path d="M8 12l3-3 2 2 3-4" /></>) },
  { id: 'announce', label: 'Announce', group: 'Communicate', art: (<><path d="M4 10v4a1 1 0 0 0 1 1h3l8 5V4l-8 5H5a1 1 0 0 0-1 1z" /><path d="M19 9.5a4 4 0 0 1 0 5" /></>) },
  { id: 'share', label: 'Share', group: 'Communicate', art: (<><circle cx="18" cy="6" r="2.5" /><circle cx="6" cy="12" r="2.5" /><circle cx="18" cy="18" r="2.5" /><path d="M8.2 10.8l7.6-3.6" /><path d="M8.2 13.2l7.6 3.6" /></>) },
  { id: 'team', label: 'Team', group: 'Communicate', art: (<><circle cx="9" cy="8" r="3.2" /><path d="M3.5 19.5a5.5 5.5 0 0 1 11 0" /><circle cx="17.5" cy="9.5" r="2.5" /><path d="M16 14.6a5 5 0 0 1 4.5 4.9" /></>) },
  { id: 'feedback', label: 'Feedback', group: 'Communicate', art: (<><path d="M20 14a2 2 0 0 1-2 2H8l-4 4V6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2z" /><path d="M9 10l2 2 4-4" /></>) },
  { id: 'handoff', label: 'Handoff', group: 'Communicate', art: (<><path d="M7 4H4v16h3" /><path d="M17 4h3v16h-3" /><path d="M9 12h6" /><path d="M13 9.5l2.5 2.5-2.5 2.5" /></>) },
  { id: 'note', label: 'Note', group: 'Communicate', art: (<><path d="M4 5a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v9l-6 6H6a2 2 0 0 1-2-2z" /><path d="M20 14h-4a2 2 0 0 0-2 2v4" /><path d="M8 8h8" /><path d="M8 12h5" /></>) },

  { id: 'convert', label: 'Convert', group: 'Transform', art: (<><path d="M4 8h12" /><path d="M13 5l3 3-3 3" /><path d="M20 16H8" /><path d="M11 13l-3 3 3 3" /></>) },
  { id: 'format', label: 'Format', group: 'Transform', art: (<><path d="M4 5h16" /><path d="M4 10h10" /><path d="M4 15h16" /><path d="M4 20h10" /></>) },
  { id: 'clean', label: 'Clean', group: 'Transform', art: (<><path d="M9 3l1.6 4.4L15 9l-4.4 1.6L9 15l-1.6-4.4L3 9l4.4-1.6z" /><path d="M17 13l.9 2.4 2.4.9-2.4.9-.9 2.4-.9-2.4-2.4-.9 2.4-.9z" /></>) },
  { id: 'merge', label: 'Merge', group: 'Transform', art: (<><path d="M5 4v5c0 2 1.5 3 3.5 3H19" /><path d="M5 20v-5c0-2 1.5-3 3.5-3" /><path d="M16 9l3 3-3 3" /></>) },
  { id: 'split', label: 'Split', group: 'Transform', art: (<><path d="M19 4v5c0 2-1.5 3-3.5 3H5" /><path d="M19 20v-5c0-2-1.5-3-3.5-3" /><path d="M8 9l-3 3 3 3" /></>) },
  { id: 'label', label: 'Label', group: 'Transform', art: (<><path d="M3 11V4h7l10 10-7 7z" /><circle cx="7" cy="8" r="1.4" /></>) },
  { id: 'redact', label: 'Redact', group: 'Transform', art: (<><path d="M4 6h16" /><rect x="4" y="10" width="12" height="4" rx="1" /><path d="M4 18h10" /></>) },
  { id: 'secure', label: 'Secure', group: 'Transform', art: (<><rect x="4.5" y="10" width="15" height="11" rx="2" /><path d="M8 10V7a4 4 0 0 1 8 0v3" /><path d="M12 14.5v3" /></>) },
  { id: 'image', label: 'Image', group: 'Transform', art: (<><rect x="3" y="5" width="18" height="14" rx="2" /><circle cx="8.5" cy="10" r="1.8" /><path d="M3.5 17l5-5 4 4 3-2.5 5 4" /></>) },
  { id: 'audio', label: 'Audio', group: 'Transform', art: (<><path d="M4 11v2" /><path d="M8 7v10" /><path d="M12 4v16" /><path d="M16 8v8" /><path d="M20 10v4" /></>) },
  { id: 'upload', label: 'Upload', group: 'Transform', art: (<><path d="M12 16V4" /><path d="M7.5 8.5L12 4l4.5 4.5" /><path d="M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4" /></>) },
  { id: 'archive', label: 'Archive', group: 'Transform', art: (<><rect x="3" y="4" width="18" height="5" rx="1.5" /><path d="M5 9v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9" /><path d="M10 13h4" /></>) },
]

export const ICON_BY_ID = new Map(PROMPT_ICONS.map((icon) => [icon.id, icon]))

export function PromptGlyph({
  id,
  className,
  size = 20,
}: {
  id: string
  className?: string
  size?: number
}) {
  const icon = ICON_BY_ID.get(id) ?? PROMPT_ICONS[0]
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      focusable={false}
    >
      {icon.art}
    </svg>
  )
}
