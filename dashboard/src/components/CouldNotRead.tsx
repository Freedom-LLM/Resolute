export function CouldNotRead({ why }: { why: string }) {
  if (why.length === 0) return null
  return (
    <p className="hint">
      These fields could not be read (Save skips them): {why}
    </p>
  )
}
