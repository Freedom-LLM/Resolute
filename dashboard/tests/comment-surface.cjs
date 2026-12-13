const fs = require('node:fs')
const ts = require('../node_modules/typescript')

function comments(text, name) {
  const file = ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true, ts.getScriptKindFromFileName(name))
  const trivia = text.split('')
  function mask(node) {
    if (ts.isJSDoc(node)) return
    const children = node.getChildren(file)
    if (children.length > 0) {
      children.forEach(mask)
      return
    }
    for (let at = node.getStart(file); at < node.getEnd(); at++) {
      if (trivia[at] !== '\n' && trivia[at] !== '\r') trivia[at] = ' '
    }
  }
  mask(file)
  const found = []
  for (const match of trivia.join('').matchAll(/\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g)) {
    const position = file.getLineAndCharacterOfPosition(match.index)
    found.push(name + ':' + (position.line + 1) + ' ' + text.slice(match.index, match.index + match[0].length).trim())
  }
  return found
}

const args = process.argv.slice(2)
const found = args[0] === '--text'
  ? comments(args[1], 'source.tsx')
  : args.flatMap(name => comments(fs.readFileSync(name, 'utf8'), name))
process.stdout.write(JSON.stringify(found))
