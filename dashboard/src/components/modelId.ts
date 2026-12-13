import { plural } from '../plural'
const MOST_SEGMENTS = 4

export function openRouterIdProblem(id: string): string | null {
  if (id.length === 0) return 'Enter the OpenRouter model id (e.g. z-ai/glm-5.3).'
  if (/[\s\u0000-\u001f\u007f]/.test(id)) return '`' + id + '` is not a model id: no spaces or control characters.'
  if (id.startsWith('/') || id.includes('\\') || id.includes('..')) return '`' + id + '` is not a model id: no leading slash, backslash or `..`.'
  if (id.startsWith('-')) return '`' + id + '` is not a model id: no leading dash.'
  const segments = id.split('/')
  if (segments.length < 2) return '`' + id + '` is not a model id: vendor/model (e.g. z-ai/glm-5.3).'
  if (segments.some((part) => part.length === 0 || part === '.' || part === '..')) return '`' + id + '` is not a model id: no empty, `.` or `..` part.'
  if (segments.length > MOST_SEGMENTS) return '`' + id + '` is not a model id: ' + plural(segments.length, 'part') + ', at most ' + MOST_SEGMENTS + '.'
  return null
}

export function modelIdProblem(provider: string, id: string): string | null {
  if (provider === 'openrouter') return openRouterIdProblem(id)
  if (id.length === 0) return 'Enter the model id.'
  if (/[\s\u0000-\u001f\u007f]/.test(id)) return '`' + id + '` is not a model id: no spaces or control characters.'
  if (id.startsWith('/') || id.includes('\\') || id.includes('..')) return '`' + id + '` is not a model id: no leading slash, backslash or `..`.'
  if (id.startsWith('-')) return '`' + id + '` is not a model id: no leading dash.'
  return null
}
