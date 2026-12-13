export function sessionName(label: unknown, project: unknown, id: unknown): string {
  const given = String(label ?? '').trim()
  if (given.length > 0) return given
  const directory = String(project ?? '').split('/').filter(Boolean).pop() ?? ''
  return directory.length > 0 ? directory : String(id ?? '')
}

export function directoryOf(project: unknown): string {
  return String(project ?? '').split('/').filter(Boolean).pop() ?? ''
}

export function startedAt(raw: unknown, now: Date, when: (date: Date, now: Date) => string): string {
  const text = String(raw ?? '')
  const at = new Date(text)
  return text.length > 0 && !Number.isNaN(at.getTime()) ? 'started ' + when(at, now).replace(/^Today at /, '') : ''
}

const SESSION_FOLDER = /^(\d{4})-(\d{2})-(\d{2}) \d{2}-\d{2}-\d{2}$/

export function isSessionFolder(name: string): boolean {
  return SESSION_FOLDER.test(name)
}

export function dayOf(raw: unknown, folder = ''): string {
  const text = String(raw ?? '')
  const at = new Date(text)
  if (text.length > 0 && !Number.isNaN(at.getTime())) {
    const two = (n: number) => String(n).padStart(2, '0')
    return `${two(at.getMonth() + 1)}-${two(at.getDate())}-${at.getFullYear()}`
  }
  const named = SESSION_FOLDER.exec(folder)
  return named === null ? '' : `${named[2]}-${named[3]}-${named[1]}`
}

export function firstWordsSaid(row: Record<string, unknown> | null): string {
  const words = typeof row?.first_words === 'string' ? row.first_words.trim() : ''
  const via = typeof row?.first_words_via === 'string' ? row.first_words_via.trim() : ''
  const from = typeof row?.first_words_from === 'string' ? row.first_words_from.trim() : ''
  if (words.length > 0 && via.length > 0) return `(via ${via}) ${words}`
  return words.length > 0 && from.length > 0 ? `(from ${from}) ${words}` : words
}
