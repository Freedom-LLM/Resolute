import { markedHidden } from '../hiddenMarks'
import type { ReactNode } from 'react'

const FENCE = /^\s*```/
const HEADING = /^(#{1,6})\s+(.*)$/
const RULE = /^\s*(-{3,}|\*{3,}|_{3,})\s*$/
const QUOTE = /^\s*>\s?(.*)$/
const BULLET = /^\s*[-*+]\s+(.*)$/
const ORDERED = /^\s*(\d+)[.)]\s+(.*)$/
const TASK = /^\[([ xX])\]\s+(.*)$/
const DIVIDER_CHARACTERS = /^[\s:|-]*$/
const INDENT = /^(\s*)/

const KEYWORDS: Record<string, string> = {
  script:
    'async await break case catch class const continue default delete do else export extends false finally for from function if import in instanceof interface let new null of return static super switch this throw true try type typeof undefined var void while yield',
  rust:
    'as async await break const continue crate else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while Some None Ok Err',
  python:
    'and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return True try while with yield',
  shell:
    'case do done elif else esac export fi for function if in local readonly return set shift then until while echo cd exit source',
  go: 'break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var nil true false',
  c: 'auto break case char class const continue default do double else enum extern false float for if int long namespace new private protected public return short sizeof static struct switch template this throw true try typedef union unsigned using void volatile while',
  sql: 'select from where and or not insert into values update set delete create table drop alter join left right inner outer on group by order having limit as null is in distinct',
  data: 'true false null yes no',
}

const LANGUAGES: Record<string, { words: string; hash: boolean; slash: boolean; dash: boolean }> = {
  js: { words: 'script', hash: false, slash: true, dash: false },
  jsx: { words: 'script', hash: false, slash: true, dash: false },
  ts: { words: 'script', hash: false, slash: true, dash: false },
  tsx: { words: 'script', hash: false, slash: true, dash: false },
  javascript: { words: 'script', hash: false, slash: true, dash: false },
  typescript: { words: 'script', hash: false, slash: true, dash: false },
  json: { words: 'data', hash: false, slash: false, dash: false },
  rust: { words: 'rust', hash: false, slash: true, dash: false },
  rs: { words: 'rust', hash: false, slash: true, dash: false },
  python: { words: 'python', hash: true, slash: false, dash: false },
  py: { words: 'python', hash: true, slash: false, dash: false },
  sh: { words: 'shell', hash: true, slash: false, dash: false },
  bash: { words: 'shell', hash: true, slash: false, dash: false },
  shell: { words: 'shell', hash: true, slash: false, dash: false },
  zsh: { words: 'shell', hash: true, slash: false, dash: false },
  go: { words: 'go', hash: false, slash: true, dash: false },
  c: { words: 'c', hash: false, slash: true, dash: false },
  h: { words: 'c', hash: false, slash: true, dash: false },
  cpp: { words: 'c', hash: false, slash: true, dash: false },
  java: { words: 'c', hash: false, slash: true, dash: false },
  cs: { words: 'c', hash: false, slash: true, dash: false },
  sql: { words: 'sql', hash: false, slash: false, dash: true },
  toml: { words: 'data', hash: true, slash: false, dash: false },
  yaml: { words: 'data', hash: true, slash: false, dash: false },
  yml: { words: 'data', hash: true, slash: false, dash: false },
  ini: { words: 'data', hash: true, slash: false, dash: false },
}

export function highlighted(body: string, lang: string): ReactNode[] {
  const known = LANGUAGES[lang.toLowerCase()]
  if (known === undefined) return [body]
  const comments = [known.slash ? '\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?(?:\\*\\/|$)' : '', known.hash ? '#[^\\n]*' : '', known.dash ? '--[^\\n]*' : '']
    .filter((one) => one.length > 0)
    .join('|')
  const words = KEYWORDS[known.words].split(' ')
  const pattern = new RegExp(
    (comments.length > 0 ? '(' + comments + ')|' : '()') +
      '("(?:[^"\\\\\\n]|\\\\.)*"|\'(?:[^\'\\\\\\n]|\\\\.)*\'|`(?:[^`\\\\]|\\\\.)*`)|' +
      '(\\b\\d[\\d_]*(?:\\.\\d+)?\\b)|' +
      '([A-Za-z_][A-Za-z0-9_]*)',
    'g',
  )
  const caseless = known.words === 'sql'
  const keyword = new Set(caseless ? words.map((one) => one.toLowerCase()) : words)
  const out: ReactNode[] = []
  let at = 0
  let n = 0
  for (const match of body.matchAll(pattern)) {
    const index = match.index ?? 0
    const kind = match[1] ? 'com' : match[2] ? 'str' : match[3] ? 'num' : keyword.has(caseless ? match[0].toLowerCase() : match[0]) ? 'kw' : ''
    if (kind === '') continue
    if (index > at) out.push(body.slice(at, index))
    out.push(
      <span key={n} className={`md__tk md__tk--${kind}`}>
        {match[0]}
      </span>,
    )
    n += 1
    at = index + match[0].length
  }
  if (at < body.length) out.push(body.slice(at))
  return out
}

const HTML_TAGS = new Set(['b', 'strong', 'i', 'em', 'u', 's', 'del', 'ins', 'mark', 'small', 'sub', 'sup', 'span', 'kbd', 'code', 'font'])
const STYLE_PROPERTIES: Record<string, string> = {
  color: 'color',
  'font-size': 'fontSize',
  'font-weight': 'fontWeight',
  'font-style': 'fontStyle',
  'text-decoration': 'textDecoration',
  'letter-spacing': 'letterSpacing',
}
const SMALLEST_TEXT_PX = 10
const LARGEST_TEXT_PX = 48
const TEXT_SIZES = ['small', 'medium', 'large', 'x-large', 'xx-large']
const TIGHTEST_SPACING_EM = -0.05
const WIDEST_SPACING_EM = 0.5
const PX_PER_EM = 16
const WEIGHTS = /^(normal|bold|bolder|lighter|[1-9]00)$/
const STYLES = /^(normal|italic|oblique)$/
const DECORATIONS = /^(none|underline|overline|line-through)( (solid|double|dotted|dashed|wavy))?$/
const NAMED_COLORS: Record<string, string> = {
  black: '#000000', white: '#ffffff', gray: '#808080', silver: '#c0c0c0', red: '#ff0000',
  maroon: '#800000', orange: '#ffa500', yellow: '#ffff00', gold: '#ffd700', olive: '#808000', lime: '#00ff00',
  green: '#008000', teal: '#008080', cyan: '#00ffff', aqua: '#00ffff', blue: '#0000ff', navy: '#000080',
  purple: '#800080', magenta: '#ff00ff', fuchsia: '#ff00ff', pink: '#ffc0cb', brown: '#a52a2a', crimson: '#dc143c',
  coral: '#ff7f50', tomato: '#ff6347', orchid: '#da70d6', violet: '#ee82ee', indigo: '#4b0082', tan: '#d2b48c',
}
const DARK_GROUND = [0x0b, 0x0d, 0x10]
const LIGHT_GROUND = [0xff, 0xff, 0xff]
const LEAST_CONTRAST = 3

function rgbOf(value: string): number[] | null {
  const named = NAMED_COLORS[value.toLowerCase()]
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(named ?? value)
  if (hex) {
    const digits = hex[1].length === 3 ? hex[1].split('').map((d) => d + d) : hex[1].match(/../g) ?? []
    return digits.map((pair) => parseInt(pair, 16))
  }
  const rgb = /^rgb\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*\)$/i.exec(value)
  if (rgb) {
    const parts = rgb.slice(1, 4).map(Number)
    return parts.every((part) => part <= 255) ? parts : null
  }
  const hsl = /^hsl\(\s*(\d{1,3}(?:\.\d+)?)\s*,\s*(\d{1,3}(?:\.\d+)?)%\s*,\s*(\d{1,3}(?:\.\d+)?)%\s*\)$/i.exec(value)
  if (hsl) {
    const [h, sat, light] = [Number(hsl[1]) % 360, Math.min(100, Number(hsl[2])) / 100, Math.min(100, Number(hsl[3])) / 100]
    const chroma = (1 - Math.abs(2 * light - 1)) * sat
    const at = (n: number) => {
      const k = (n + h / 30) % 12
      return Math.round(255 * (light - chroma / 2 * Math.max(-1, Math.min(k - 3, 9 - k, 1))))
    }
    return [at(0), at(8), at(4)]
  }
  return null
}

function luminance(rgb: number[]): number {
  const [r, g, b] = rgb.map((part) => {
    const c = part / 255
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4)
  })
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

function contrast(a: number[], b: number[]): number {
  const [x, y] = [luminance(a), luminance(b)]
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05)
}

function readableColor(value: string): boolean {
  const rgb = rgbOf(value)
  return rgb !== null && contrast(rgb, DARK_GROUND) >= LEAST_CONTRAST && contrast(rgb, LIGHT_GROUND) >= LEAST_CONTRAST
}

function readableSize(value: string): boolean {
  if (TEXT_SIZES.includes(value.toLowerCase())) return true
  const px = /^(\d+(?:\.\d+)?)px$/.exec(value)
  return px !== null && Number(px[1]) >= SMALLEST_TEXT_PX && Number(px[1]) <= LARGEST_TEXT_PX
}

function readableSpacing(value: string): boolean {
  if (value === 'normal') return true
  const sized = /^(-?\d+(?:\.\d+)?)(em|px)$/.exec(value)
  if (sized === null) return false
  const em = sized[2] === 'em' ? Number(sized[1]) : Number(sized[1]) / PX_PER_EM
  return em >= TIGHTEST_SPACING_EM && em <= WIDEST_SPACING_EM
}

const READABLE: Record<string, (value: string) => boolean> = {
  color: readableColor,
  'font-size': readableSize,
  'font-weight': (value) => WEIGHTS.test(value),
  'font-style': (value) => STYLES.test(value),
  'text-decoration': (value) => DECORATIONS.test(value),
  'letter-spacing': readableSpacing,
}

export function safeStyle(raw: string): Record<string, string> {
  const out: Record<string, string> = {}
  for (const declaration of raw.split(';')) {
    const split = declaration.indexOf(':')
    if (split < 0) continue
    const property = declaration.slice(0, split).trim().toLowerCase()
    const value = declaration.slice(split + 1).trim().replace(/\s+/g, ' ')
    const named = STYLE_PROPERTIES[property]
    if (named === undefined || value.length === 0 || value.length > 60) continue
    if (!READABLE[property](value)) continue
    out[named] = value
  }
  return out
}

function attributeIn(attributes: string, name: string): string | null {
  const found = new RegExp('(?:^|\\s)' + name + '\\s*=\\s*(?:"([^"]*)"|\'([^\']*)\'|([^\\s"\'>]+))', 'i').exec(attributes)
  return found === null ? null : (found[1] ?? found[2] ?? found[3] ?? '')
}

const OPEN_TAG = /<([a-zA-Z]+)((?:\s[^<>]*)?)(\/?)>/

type Span = { start: number; end: number }

function closingsOf(text: string, tag: string): Map<number, Span> {
  const tags = new RegExp('<(/?)' + tag + '(?:\\s[^<>]*)?>', 'gi')
  const open: number[] = []
  const closings = new Map<number, Span>()
  for (let found = tags.exec(text); found !== null; found = tags.exec(text)) {
    if (found[1] !== '/') open.push(found.index)
    else if (open.length > 0) closings.set(open.pop() as number, { start: found.index, end: found.index + found[0].length })
  }
  return closings
}

const DEEPEST_HTML = 16
const SHRINKING_TAGS = new Set(['small', 'sub', 'sup'])

function withSafeHtml(text: string, key: string, depth = 0, shrunk = false): ReactNode[] {
  const out: ReactNode[] = []
  let at = 0
  let n = 0
  const tags = new RegExp(OPEN_TAG.source, 'g')
  const paired = new Map<string, Map<number, Span>>()
  const closingAt = (tag: string, at: number): Span | null => {
    let closings = paired.get(tag)
    if (closings === undefined) {
      closings = closingsOf(text, tag)
      paired.set(tag, closings)
    }
    return closings.get(at) ?? null
  }
  for (let found = tags.exec(text); found !== null; found = tags.exec(text)) {
    const tag = found[1].toLowerCase()
    const id = `${key}-h${n}`
    if (tag === 'br') {
      if (found.index > at) out.push(...inline(text.slice(at, found.index), `${id}t`))
      out.push(<br key={id} />)
      n += 1
      at = found.index + found[0].length
      continue
    }
    if (!HTML_TAGS.has(tag) || found[3] === '/' || depth >= DEEPEST_HTML) continue
    const close = closingAt(tag, found.index)
    if (close === null) continue
    if (found.index > at) out.push(...inline(text.slice(at, found.index), `${id}t`))
    const style = safeStyle(attributeIn(found[2], 'style') ?? '')
    if (tag === 'font') {
      const color = attributeIn(found[2], 'color')
      if (color !== null) Object.assign(style, safeStyle(`color: ${color}`))
    }
    const shrinks = SHRINKING_TAGS.has(tag)
    const Tag = (tag === 'font' || (shrinks && shrunk) ? 'span' : tag) as 'span'
    const inner = text.slice(found.index + found[0].length, close.start)
    out.push(
      <Tag key={id} className="md__html" style={Object.keys(style).length > 0 ? style : undefined}>
        {withSafeHtml(inner, id, depth + 1, shrunk || shrinks)}
      </Tag>,
    )
    n += 1
    at = close.end
    tags.lastIndex = close.end
  }
  if (at < text.length) out.push(...inline(text.slice(at), `${key}-r`))
  return out
}

function withoutEdges(text: string, trimmed: (code: number) => boolean): string {
  let start = 0
  let end = text.length
  while (start < end && trimmed(text.charCodeAt(start))) start += 1
  while (end > start && trimmed(text.charCodeAt(end - 1))) end -= 1
  return text.slice(start, end)
}

function withoutClosingHashes(text: string): string {
  const kept = text.trimEnd()
  let end = kept.length
  while (end > 0 && kept[end - 1] === '#') end -= 1
  if (end === kept.length || end === 0 || kept[end - 1].trimEnd() === kept[end - 1]) return text
  return kept.slice(0, end).trimEnd()
}

const SCHEME = /^[a-zA-Z][a-zA-Z0-9+.-]*:/
const SAFE_SCHEME = /^(https?|mailto):/i

function safeHref(raw: string): string | null {
  const url = withoutEdges(raw.replace(/[\t\n\r]/g, ''), (code) => code <= 0x20)
  if (url.length === 0) return null
  if (/^[\\/]{2}/.test(url)) return null
  if (!SCHEME.test(url)) return url
  return SAFE_SCHEME.test(url) ? url : null
}

function linkHost(href: string): string {
  try {
    const target = new URL(href, typeof window === 'undefined' ? undefined : window.location?.href)
    return target.host || (target.protocol === 'mailto:' ? target.pathname.split('@').pop() ?? href : 'This page')
  } catch {
    return SCHEME.test(href) ? href : 'This page'
  }
}

function cells(row: string): string[] {
  return row
    .replace(/^\s*\|/, '')
    .replace(/\|\s*$/, '')
    .split('|')
    .map((cell) => cell.trim())
}

export const LONGEST_UNBROKEN_CHIP = 40

export function withCodeSpans(text: string): ReactNode[] {
  const parts = text.split(/(`[^`]+`)/)
  const isCode = (part: string | undefined) => part !== undefined && part.length > 2 && part.startsWith('`') && part.endsWith('`')
  return parts.map((part, n) => {
    if (!isCode(part)) {
      return isCode(parts[n - 1]) && parts[n - 1].length - 2 <= LONGEST_UNBROKEN_CHIP ? part.replace(/^[.,;:!?)]+/, '') : part
    }
    const said = part.slice(1, -1)
    const short = said.length <= LONGEST_UNBROKEN_CHIP
    const chip = (
      <code key={n} className={short ? 'md__code md__chip' : 'md__code md__chip md__chip--long'}>
        {said}
      </code>
    )
    const after = short ? (parts[n + 1] ?? '').match(/^[.,;:!?)]+/)?.[0] ?? '' : ''
    return after.length === 0 ? chip : (
      <span key={n} className="md__chipWith">
        {chip}
        {after}
      </span>
    )
  })
}

function nextOf(text: string, wanted: string): (from: number) => number {
  let searched = Infinity
  let found = -1
  return (from) => {
    if (from >= searched && (found < 0 || from <= found)) return found
    searched = from
    found = text.indexOf(wanted, from)
    return found
  }
}

function inline(text: string, key: string): ReactNode[] {
  const out: ReactNode[] = []
  const pattern =
    /(`[^`]+`)|(!?\[)|(\*\*[^*]+\*\*)|(__[^_]+__)|(~~[^~]+~~)|(\*[^*]+\*)|(_[^_]+_)/g

  const nextBracket = nextOf(text, ']')
  const nextParen = nextOf(text, ')')
  let at = 0
  let match = pattern.exec(text)
  let n = 0

  while (match) {
    let token = match[0]
    if (match[2] !== undefined) {
      const label = text.indexOf('[', match.index)
      const closes = nextBracket(label + 1)
      const ends = closes >= 0 && text[closes + 1] === '(' ? nextParen(closes + 2) : -1
      if (ends < 0) {
        pattern.lastIndex = match.index + 1
        match = pattern.exec(text)
        continue
      }
      token = text.slice(match.index, ends + 1)
      pattern.lastIndex = ends + 1
    }
    if (match.index > at) out.push(text.slice(at, match.index))
    const id = `${key}-${n}`
    n += 1

    if (token.startsWith('`')) {
      out.push(
        <code key={id} className="md__code">
          {token.slice(1, -1)}
        </code>,
      )
    } else if (token.startsWith('[') || token.startsWith('![')) {
      const body = token.startsWith('!') ? token.slice(1) : token
      const split = body.indexOf('](')
      const label = body.slice(1, split)
      const href = safeHref(body.slice(split + 2, -1))
      out.push(
        href ? (
          <a key={id} className="md__link" href={href} title={linkHost(href)} target="_blank" rel="noreferrer">
            {inline(label, id)}
          </a>
        ) : (
          <span key={id} className="md__deadLink" title="Blocked link">
            {inline(label, id)}
          </span>
        ),
      )
    } else if (token.startsWith('**') || token.startsWith('__')) {
      out.push(<strong key={id}>{inline(token.slice(2, -2), id)}</strong>)
    } else if (token.startsWith('~~')) {
      out.push(<del key={id}>{inline(token.slice(2, -2), id)}</del>)
    } else {
      out.push(<em key={id}>{inline(token.slice(1, -1), id)}</em>)
    }

    at = match.index + token.length
    match = pattern.exec(text)
  }

  if (at < text.length) out.push(text.slice(at))
  return out
}

type Item = { text: string; done: boolean | null; ordered: boolean; children: Item[] }

function listItems(lines: string[], from: number): { items: Item[]; next: number } {
  const roots: Item[] = []
  const open: { indent: number; item: Item }[] = []
  let i = from
  while (i < lines.length && (BULLET.test(lines[i]) || ORDERED.test(lines[i]))) {
    const indent = (INDENT.exec(lines[i]) as RegExpExecArray)[1].replace(/\t/g, '    ').length
    const bullet = BULLET.exec(lines[i])
    const order = ORDERED.exec(lines[i])
    const raw = bullet ? bullet[1] : order ? order[2] : ''
    const task = TASK.exec(raw)
    const item: Item = {
      text: task ? task[2] : raw,
      done: task ? task[1].toLowerCase() === 'x' : null,
      ordered: bullet === null,
      children: [],
    }
    while (open.length > 0 && open[open.length - 1].indent >= indent) open.pop()
    if (open.length === 0 && roots.length > 0 && roots[0].ordered !== item.ordered) break
    if (open.length === 0) roots.push(item)
    else open[open.length - 1].item.children.push(item)
    open.push({ indent, item })
    i += 1
  }
  return { items: roots, next: i }
}

function drawnList(items: Item[], id: string, chat: boolean): ReactNode {
  const tasks = items.some((item) => item.done !== null)
  const List = items[0]?.ordered ? 'ol' : 'ul'
  return (
    <List key={id} className={tasks ? 'md__list md__list--task' : 'md__list'}>
      {items.map((item, index) => (
        <li key={index} className={item.done !== null ? 'md__task' : undefined}>
          {item.done !== null ? (
            <input type="checkbox" checked={item.done} readOnly tabIndex={-1} aria-label={item.done ? 'Done' : 'Not done'} />
          ) : null}
          <span>{spans(item.text, `${id}-${index}`, chat)}</span>
          {item.children.length > 0 ? drawnList(item.children, `${id}-${index}-in`, chat) : null}
        </li>
      ))}
    </List>
  )
}

function spans(text: string, key: string, chat: boolean): ReactNode[] {
  return chat ? withSafeHtml(text, key) : inline(text, key)
}

function withBreaks(lines: string[], key: string, chat: boolean): ReactNode[] {
  if (!chat) return spans(lines.join(' '), key, chat)
  return lines.flatMap((line, n) => (n === 0 ? spans(line, `${key}-${n}`, chat) : [<br key={`${key}-br${n}`} />, ...spans(line, `${key}-${n}`, chat)]))
}

function alignmentOf(divider: string): ('left' | 'center' | 'right' | undefined)[] {
  return cells(divider).map((cell) => {
    const left = cell.startsWith(':')
    const right = cell.endsWith(':')
    return left && right ? 'center' : right ? 'right' : left ? 'left' : undefined
  })
}

export default function Markdown({ text, chat = false }: { text: string; chat?: boolean }) {
  const lines = (chat ? markedHidden(text) : text).split('\n')
  const blocks: ReactNode[] = []
  let i = 0
  let key = 0

  while (i < lines.length) {
    const line = lines[i]
    const id = `b${key}`
    key += 1

    if (FENCE.test(line)) {
      const lang = line.replace(/^\s*```/, '').trim()
      const body: string[] = []
      i += 1
      while (i < lines.length && !FENCE.test(lines[i])) {
        body.push(lines[i])
        i += 1
      }
      i += 1
      blocks.push(
        <pre key={id} className="md__pre" data-lang={lang || undefined}>
          <code>{highlighted(body.join('\n'), lang)}</code>
        </pre>,
      )
      continue
    }

    if (RULE.test(line)) {
      blocks.push(<hr key={id} className="md__rule" />)
      i += 1
      continue
    }

    const heading = HEADING.exec(line)
    if (heading) {
      const level = heading[1].length
      const Tag = `h${Math.min(level, 6)}` as 'h1'
      blocks.push(
        <Tag key={id} className={`md__h md__h${level}`}>
          {spans(withoutClosingHashes(heading[2]), id, chat)}
        </Tag>,
      )
      i += 1
      continue
    }

    if (QUOTE.test(line)) {
      const body: string[] = []
      while (i < lines.length && QUOTE.test(lines[i])) {
        body.push((QUOTE.exec(lines[i]) as RegExpExecArray)[1])
        i += 1
      }
      blocks.push(
        <blockquote key={id} className="md__quote">
          {withBreaks(body, id, chat)}
        </blockquote>,
      )
      continue
    }

    if (
      line.includes('|') &&
      i + 1 < lines.length &&
      lines[i + 1].includes('-') &&
      DIVIDER_CHARACTERS.test(lines[i + 1])
    ) {
      const head = cells(line)
      const aligned = alignmentOf(lines[i + 1])
      i += 2
      const rows: string[][] = []
      while (i < lines.length && lines[i].includes('|') && lines[i].trim() !== '') {
        rows.push(cells(lines[i]))
        i += 1
      }
      blocks.push(
        <div key={id} className="md__tableWrap">
          <table className="md__table">
            <thead>
              <tr>
                {head.map((cell, c) => (
                  <th key={c} style={aligned[c] ? { textAlign: aligned[c] } : undefined}>{spans(cell, `${id}-h${c}`, chat)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, r) => (
                <tr key={r}>
                  {head.map((_, c) => (
                    <td key={c} style={aligned[c] ? { textAlign: aligned[c] } : undefined}>{spans(row[c] ?? '', `${id}-${r}-${c}`, chat)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      )
      continue
    }

    if (BULLET.test(line) || ORDERED.test(line)) {
      const listed = listItems(lines, i)
      i = listed.next
      blocks.push(drawnList(listed.items, id, chat))
      continue
    }

    if (line.trim() === '') {
      i += 1
      continue
    }

    const para: string[] = []
    while (
      i < lines.length &&
      lines[i].trim() !== '' &&
      !FENCE.test(lines[i]) &&
      !HEADING.test(lines[i]) &&
      !RULE.test(lines[i]) &&
      !QUOTE.test(lines[i]) &&
      !BULLET.test(lines[i]) &&
      !ORDERED.test(lines[i])
    ) {
      para.push(lines[i])
      i += 1
    }
    blocks.push(
      <p key={id} className="md__p">
        {withBreaks(para, id, chat)}
      </p>,
    )
  }

  if (blocks.length === 0) {
    return chat ? null : <p className="md__empty">Nothing to preview yet.</p>
  }

  return <div className={chat ? 'md md--chat' : 'md'}>{blocks}</div>
}
