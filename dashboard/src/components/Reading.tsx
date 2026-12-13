export function Reading({ what }: { what: string }) {
  return (
    <p className="hint" role="status">
      Reading {what}.
    </p>
  )
}
