import { createContext, forwardRef, useContext } from 'react'
import type { ButtonHTMLAttributes, FieldsetHTMLAttributes, FormHTMLAttributes, InputHTMLAttributes, SelectHTMLAttributes, TextareaHTMLAttributes, ReactNode } from 'react'
import { usePageLevel, useServerPageLevel } from './decideAsk'
import { PageLevelContext, pageMay, pageNeeds, type PageLevel } from './pageLevel'

export function PageLevelScope({ children }: { children: ReactNode }) {
  const level = useServerPageLevel()
  return <PageLevelContext.Provider value={level}>{children}</PageLevelContext.Provider>
}

export function usePageAction(needed: PageLevel) {
  const level = usePageLevel()
  return { allowed: pageMay(level, needed), reason: pageNeeds(level, needed) }
}

const ActionLevel = createContext<PageLevel>('write')

export function PageActionScope({ needed, children }: { needed: PageLevel; children: ReactNode }) {
  return <ActionLevel.Provider value={needed}>{children}</ActionLevel.Provider>
}

function useControl(needed?: PageLevel) {
  const enclosing = useContext(ActionLevel)
  return usePageAction(needed ?? enclosing)
}

type Leveled<T> = T & { needed?: PageLevel }

export const PageActionButton = forwardRef<HTMLButtonElement, Leveled<ButtonHTMLAttributes<HTMLButtonElement>>>(function PageActionButton({ needed, disabled, title, onClick, ...props }, ref) {
  const access = useControl(needed)
  return <button {...props} ref={ref} disabled={disabled || !access.allowed} title={access.allowed ? title : access.reason} onClick={event => { if (access.allowed) return onClick?.(event) }} />
})

export const PageActionInput = forwardRef<HTMLInputElement, Leveled<InputHTMLAttributes<HTMLInputElement>>>(function PageActionInput({ needed, disabled, title, onChange, onKeyDown, onBlur, ...props }, ref) {
  const access = useControl(needed)
  return <input {...props} ref={ref} disabled={disabled || !access.allowed} title={access.allowed ? title : access.reason} onChange={event => { if (access.allowed) return onChange?.(event) }} onKeyDown={event => { if (access.allowed) return onKeyDown?.(event) }} onBlur={event => { if (access.allowed) return onBlur?.(event) }} />
})

export const PageActionSelect = forwardRef<HTMLSelectElement, Leveled<SelectHTMLAttributes<HTMLSelectElement>>>(function PageActionSelect({ needed, disabled, title, onChange, ...props }, ref) {
  const access = useControl(needed)
  return <select {...props} ref={ref} disabled={disabled || !access.allowed} title={access.allowed ? title : access.reason} onChange={event => { if (access.allowed) return onChange?.(event) }} />
})

export const PageActionTextarea = forwardRef<HTMLTextAreaElement, Leveled<TextareaHTMLAttributes<HTMLTextAreaElement>>>(function PageActionTextarea({ needed, disabled, title, onChange, onKeyDown, ...props }, ref) {
  const access = useControl(needed)
  return <textarea {...props} ref={ref} disabled={disabled || !access.allowed} title={access.allowed ? title : access.reason} onChange={event => { if (access.allowed) return onChange?.(event) }} onKeyDown={event => { if (access.allowed) return onKeyDown?.(event) }} />
})

export function PageActionFields({ needed, disabled, title, style, ...props }: Leveled<FieldsetHTMLAttributes<HTMLFieldSetElement>>) {
  const access = useControl(needed)
  return <fieldset {...props} style={{ border: 0, padding: 0, margin: 0, minWidth: 0, ...style }} disabled={disabled || !access.allowed} title={access.allowed ? title : access.reason} />
}

export function PageActionForm({ needed = 'write', title, onSubmit, children, ...props }: Leveled<FormHTMLAttributes<HTMLFormElement>>) {
  const access = useControl(needed)
  return <form {...props} title={access.allowed ? title : access.reason} onSubmit={event => { if (access.allowed) onSubmit?.(event); else event.preventDefault() }}><PageActionScope needed={needed}>{children}</PageActionScope></form>
}

const WRITE_SETTINGS = ['display.', 'paste_collapse_threshold', 'paste_collapse_char_threshold', 'context_management.', 'memory.', 'skills.', 'reporting.', 'scan.', 'model_timeout_sec', 'model_max_retries', 'event_payload_inline_threshold_bytes']

export function pageSettingLevel(key: string): PageLevel {
  return WRITE_SETTINGS.some(held => held.endsWith('.') ? key.startsWith(held) : key === held) ? 'write' : 'admin'
}

export function pageSettingsLevel(keys: string[]): PageLevel {
  return keys.some(key => pageSettingLevel(key) === 'admin') ? 'admin' : 'write'
}
