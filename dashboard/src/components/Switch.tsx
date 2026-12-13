import { PageActionButton } from './PageActions'
import type { PageLevel } from './pageLevel'
export default function Switch({
  checked,
  onChange,
  labelledBy,
  needed,
  disabled = false,
}: {
  checked: boolean
  onChange: (next: boolean) => void
  labelledBy: string
  needed?: PageLevel
  disabled?: boolean
}) {
  return (
    <PageActionButton needed={needed}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-labelledby={labelledBy}
      className={checked ? 'switch switch--on' : 'switch'}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="switch__knob" />
    </PageActionButton>
  )
}
