const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const ORIGIN = 'http://127.0.0.1:7777/'
const NOTE = [
  '# Findings <img src=x onerror=alert(1)>',
  '',
  'Read the [report](https://example.org/report) and <b>act</b> <script>alert(2)</script>.',
  '',
  '- [run me](javascript:alert(3)) [run me too](JaVaScRiPt:alert(4)) [page](data:text/html,<b>x</b>)',
  '- [tabbed](java\tscript:alert(5)) [spaced]( javascript:alert(6)) [elsewhere](//elsewhere.example/)',
  '- ![beacon](https://elsewhere.example/seen.png) [file](file:///etc/passwd) [vb](vbscript:msgbox)',
  '- [one](/\\elsewhere.example/) [two](\\\\elsewhere.example/) [three](\\/elsewhere.example/) [four](/\\/elsewhere.example/) [five]( \\\\elsewhere.example/) [notes](notes/today.md) [root](/settings)',
].join('\n')

const SINKS = /dangerouslySetInnerHTML|\.innerHTML\b|\.outerHTML\b|insertAdjacentHTML|document\.write|\bsrcdoc\b|new Function\(|\beval\(/

function sources(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const at = path.join(dir, entry.name)
    if (entry.isDirectory()) return sources(at)
    return /\.(ts|tsx)$/.test(entry.name) ? [at] : []
  })
}

async function main() {
  const module = harness.load(path.join(harness.src, 'components/Markdown.tsx'), {
    level: 'admin',
    globals: { String, Array, Math, RegExp },
    imports: { react, 'react/jsx-runtime': jsx },
  })
  const tree = await mount(module.default, { text: NOTE }).settle()
  const all = nodes(tree)
  const links = all.filter(node => node.type === 'a')
  assert.ok(links.some(node => node.props.href === 'https://example.org/report'), 'the control failed: an ordinary https link did not render as a link')
  assert.ok(links.some(node => node.props.href === 'notes/today.md') && links.some(node => node.props.href === '/settings'), 'the control failed: a link within the page did not render as a link')
  assert.ok(textOf(tree).includes('<b>act</b>') && textOf(tree).includes('<script>alert(2)</script>'), 'the control failed: tags in the note are not shown as the text they are')
  for (const node of all) {
    assert.ok(typeof node.type === 'string' || node.type === 'fragment', 'the preview drew a component it was not expected to: ' + String(node.type))
    assert.ok(!('dangerouslySetInnerHTML' in node.props), 'the preview hands note text to the page as HTML: ' + node.type)
    assert.ok(!['img', 'script', 'iframe', 'object', 'embed', 'style', 'link'].includes(node.type), 'a note draws a ' + node.type + ', which fetches or runs what the note names')
  }
  for (const link of links) {
    const target = new URL(link.props.href, ORIGIN)
    assert.ok(['http:', 'https:', 'mailto:'].includes(target.protocol), 'a link in a note opens ' + link.props.href)
    const named = /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(link.props.href)
    assert.ok(named || target.origin === new URL(ORIGIN).origin, 'a link that names no scheme leaves the page for ' + target.host + ': ' + link.props.href)
  }
  console.log('PASS note preview: ' + links.length + ' link(s) drawn, every one http, https or mailto; tags and scripts shown as text; no image fetched')

  const REPLY = [
    '# Plan',
    '## Steps',
    'First **bold** and *italic* and `code`.',
    'Second line of the same paragraph.',
    '',
    '- top',
    '  - nested',
    '1. one',
    '',
    '| Name | Count |',
    '| :--- | ---: |',
    '| apples | 3 |',
    '',
    '```rust',
    'fn main() { let n = 42; println!("hi"); } // done',
    '```',
    '',
    '> quoted',
    '',
    'See [docs](https://example.org/docs).',
  ].join('\n')
  const reply = await mount(module.default, { text: REPLY, chat: true }).settle()
  const drawn = nodes(reply)
  const typed = type => drawn.filter(node => node.type === type)
  assert.equal(typed('h1').length, 1, 'a # heading in a reply is not drawn as a heading')
  assert.equal(typed('h2').length, 1, 'a ## heading in a reply is not drawn as a smaller heading')
  assert.notEqual(typed('h1')[0].props.className, typed('h2')[0].props.className, 'two heading levels are drawn alike')
  assert.ok(typed('strong').some(node => textOf(node) === 'bold') && typed('em').some(node => textOf(node) === 'italic'), 'bold or italic in a reply is drawn as its asterisks')
  assert.ok(typed('br').length >= 1, 'a line break inside a reply paragraph is lost')
  const lists = drawn.filter(node => node.type === 'ul' || node.type === 'ol')
  assert.ok(lists.some(list => nodes(list).filter(node => node.type === 'ul').length >= 2), 'a nested list item is drawn flat')
  assert.ok(typed('ol').length === 1, 'a numbered list is not drawn as one')
  const cellsDrawn = typed('td')
  assert.equal(cellsDrawn.length, 2, 'a table in a reply is not drawn as rows and columns: ' + cellsDrawn.length + ' cells')
  assert.equal(cellsDrawn[1].props.style?.textAlign, 'right', 'a right-aligned table column is not aligned')
  const tokens = drawn.filter(node => typeof node.props?.className === 'string' && node.props.className.startsWith('md__tk '))
  const kinds = new Set(tokens.map(node => node.props.className.split('--')[1]))
  for (const kind of ['kw', 'str', 'num', 'com']) assert.ok(kinds.has(kind), 'a code block is not highlighted: no ' + kind + ' token in ' + JSON.stringify([...kinds]))
  assert.ok(textOf(typed('pre')[0]) === 'fn main() { let n = 42; println!("hi"); } // done', 'highlighting changed the code it shows: ' + textOf(typed('pre')[0]))
  assert.equal(typed('blockquote').length, 1, 'a quote in a reply is not drawn as one')
  assert.ok(typed('a').some(node => node.props.href === 'https://example.org/docs'), 'a link in a reply is not a link')
  console.log('PASS chat markdown: headings at two sizes, bold, italic, line breaks, a nested list, an aligned table, ' + tokens.length + ' highlighted code tokens, a quote and a link')

  const STYLED = [
    'A <span style="color: #c0392b; font-size: 20px; font-weight: bold">red</span> word, <b onclick="alert(1)">bold</b>, <mark>marked</mark> and a<br>break.',
    '<span style="background-image: url(https://elsewhere.example/seen.png)">beacon</span> <span style="color: expression(alert(1))">old</span> <span style="font-size: 400px">huge</span> <span style="position: fixed; top: 0">pinned</span>',
    '<img src=x onerror=alert(1)> <script>alert(2)</script> <a href="javascript:alert(3)">run</a> <iframe src="https://elsewhere.example"></iframe> <style>body{display:none}</style> <span style="color: var(--x)">v</span>',
    '<font color="green">green</font> <b>unclosed',
  ].join('\n\n')
  const styled = await mount(module.default, { text: STYLED, chat: true }).settle()
  const html = nodes(styled)
  const red = html.find(node => node.type === 'span' && textOf(node) === 'red')
  assert.ok(red && red.props.style && red.props.style.color === '#c0392b' && red.props.style.fontSize === '20px' && red.props.style.fontWeight === 'bold', 'the control failed: an allowed color and size are not drawn: ' + JSON.stringify(red && red.props.style))
  assert.ok(html.some(node => node.type === 'b' && textOf(node) === 'bold') && html.some(node => node.type === 'mark'), 'the control failed: an allowed tag is not drawn')
  assert.ok(html.some(node => node.type === 'span' && textOf(node) === 'green' && node.props.style?.color === 'green'), 'the control failed: a font color is not drawn')
  for (const word of ['beacon', 'old', 'huge', 'pinned', 'v']) {
    const one = html.find(node => node.type === 'span' && textOf(node) === word)
    assert.ok(one, 'the control failed: the span around ' + word + ' was not drawn')
    assert.equal(one.props.style, undefined, 'a reply styles text with something outside the allowed list (' + word + '): ' + JSON.stringify(one.props.style))
  }
  for (const node of html) {
    assert.ok(typeof node.type === 'string' || node.type === 'fragment', 'the reply drew a component: ' + String(node.type))
    assert.ok(!['img', 'script', 'iframe', 'object', 'embed', 'style', 'link', 'a', 'video', 'audio', 'source'].includes(node.type), 'a reply\'s HTML draws a ' + node.type + ', which fetches or runs what the reply names')
    const handlers = Object.keys(node.props).filter(name => /^on/i.test(name) || name === 'dangerouslySetInnerHTML' || name === 'href' || name === 'src')
    assert.deepEqual(handlers, [], 'a reply\'s HTML carries ' + handlers.join(', ') + ' onto the page on a ' + node.type)
  }
  const shown = textOf(styled)
  assert.ok(shown.includes('<script>alert(2)</script>') && shown.includes('<img src=x onerror=alert(1)>') && shown.includes('<b>unclosed'), 'a tag outside the allowed list, or an unclosed one, is not shown as the text it is')
  console.log('PASS chat html: allowed tags, colors and sizes drawn; scripts, handlers, images, frames, links, url() and unbounded sizes shown as text or dropped')

  const hiding = [
    'font-size: 0px', 'font-size: 0.01em', 'font-size: 9px', 'font-size: 50%', 'font-size: x-small', 'font-size: 0.75em',
    'letter-spacing: -999px', 'letter-spacing: -0.1em', 'letter-spacing: 1em', 'letter-spacing: 9px',
    'color: transparent', 'color: rgba(0,0,0,0)', 'color: rgba(255,0,0,0.5)', 'color: #ff000000', 'color: #f008', 'color: hsla(0,100%,50%,0.1)',
    'color: currentColor', 'color: black', 'color: white', 'color: #0b0d10', 'color: #fefefe', 'background-color: #f2ebe1',
  ]
  const hidden = await mount(module.default, { text: hiding.map((style, n) => `<span style="${style}">h${n}</span>`).join(' '), chat: true }).settle()
  for (const [n, style] of hiding.entries()) {
    const span = nodes(hidden).find(node => node.type === 'span' && textOf(node) === 'h' + n)
    assert.ok(span, 'the control failed: the span styled ' + style + ' was not drawn')
    assert.equal(span.props.style, undefined, 'Text styled "' + style + '" is drawn with that style, which can hide it from the reader while a copy still carries it')
  }
  const kept = await mount(module.default, { text: '<span style="font-size: 12px; letter-spacing: 0.1em; color: #c0392b; font-weight: bold; background-color: #c0392b">k</span>', chat: true }).settle()
  const keptStyle = nodes(kept).find(node => node.type === 'span' && textOf(node) === 'k').props.style
  assert.equal(JSON.stringify(keptStyle), JSON.stringify({ fontSize: '12px', letterSpacing: '0.1em', color: '#c0392b', fontWeight: 'bold' }), 'the control failed: readable styles are not kept, or a background that can match the text color is: ' + JSON.stringify(keptStyle))
  const tiny = await mount(module.default, { text: '<small><small><sub><sup><small>deep</small></sup></sub></small></small>', chat: true }).settle()
  const shrinking = nodes(tiny).filter(node => ['small', 'sub', 'sup'].includes(node.type))
  assert.equal(shrinking.length, 1, 'Shrinking tags nested in each other compound until the text is too small to read: ' + shrinking.length + ' drawn')
  const deep = await mount(module.default, { text: '<b>'.repeat(20) + 'x' + '</b>'.repeat(20), chat: true }).settle()
  const bolds = nodes(deep).filter(node => node.type === 'b').length
  assert.equal(bolds, 16, 'Inline HTML nests without a cap (' + bolds + ' levels drawn), so a reply of deeply nested tags can stall the page')
  assert.ok(textOf(deep).includes('<b>'), 'the control failed: tags past the cap are not shown as text')
  const flipped = await mount(module.default, { text: 'Run `ls`\u202E fr- mr\u2066 x\u2069 and\u200B more', chat: true }).settle()
  const flippedText = textOf(flipped)
  assert.ok(!/[\u202A-\u202E\u2066-\u2069\u200B-\u200F]/.test(flippedText), 'A reply keeps a bidi override or zero-width character, which can make it read as something it does not hold: ' + JSON.stringify(flippedText))
  assert.ok(flippedText.includes('<U+202E>') && flippedText.includes('<U+2066>') && flippedText.includes('<U+200B>'), 'A bidi override or zero-width character in a reply is dropped without a mark: ' + JSON.stringify(flippedText))
  const more = ['\u{E0041}', '\u{E007F}', '\u00AD', '\u034F', '\u115F', '\u1160', '\u3164', '\uFFA0']
  const tagged = textOf(await mount(module.default, { text: 'safe' + more.join('x') + 'end', chat: true }).settle())
  for (const hidden of more) {
    const mark = '<U+' + hidden.codePointAt(0).toString(16).toUpperCase().padStart(4, '0') + '>'
    assert.ok(!tagged.includes(hidden) && tagged.includes(mark), 'A reply keeps ' + mark + ' unmarked, a character that reads as nothing: ' + JSON.stringify(tagged))
  }
  const note = await mount(module.default, { text: 'a\u202Eb' }).settle()
  assert.ok(textOf(note).includes('\u202E'), 'the control failed: a note (not chat) is changed')
  console.log('PASS hidden text: ' + hiding.length + ' hiding styles (tiny or relative sizes, extreme spacing, see-through or low-contrast colors, backgrounds) drawn unstyled, shrinking tags do not compound, inline HTML stops nesting at 16, and bidi and zero-width characters are marked')

  const found = sources(harness.src).flatMap(file =>
    fs.readFileSync(file, 'utf8').split('\n').map((line, at) => [file, at + 1, line]).filter(([, , line]) => SINKS.test(line)),
  )
  const read = sources(harness.src).length
  assert.ok(read > 50, 'the control failed: only ' + read + ' page source files were read')
  assert.deepEqual(found.map(([file, at, line]) => path.relative(harness.src, file) + ':' + at + ': ' + line.trim()), [], 'the page puts text into the page as markup')
  console.log('PASS page sources: ' + read + ' files read, none hands text to the page as HTML or code')
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
