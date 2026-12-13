const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const ts = require('../node_modules/typescript')

const root = path.join(__dirname, '../src')
const readTypes = new Set(['resize', 'detach', 'modes', 'chronicle.steps', 'chronicle.event', 'session.events', 'session.grants', 'plugins', 'skills', 'canaries', 'projects', 'project.board', 'project.report', 'project.log', 'project.settings', 'providers', 'models', 'agents', 'settings', 'deploy.targets', 'update.status', 'list', 'latest', 'status', 'version', 'daemon.status', 'agent.sessions', 'dashboard'])
const readActions = new Set(['list', 'get', 'search', 'favorites', 'categories', 'read', 'folders', 'runs', 'deliveries', 'due', 'schedule.compose', 'between', 'day', 'next', 'reminders', 'notices'])
const writers = new Set(['save', 'writeSettings', 'writeSecrets', 'onSave', 'onCreate', 'onDelete', 'onRename', 'onNewSession', 'onToggleTheme', 'onAnswer', 'onConfirm', 'onIgnore', 'onSnooze', 'onChooseModel', 'onRemove', 'onSet', 'onSetValue', 'onRevoke', 'onApprove', 'onAdd', 'onUpdate'])
const navigation = new Set(['onKeep', 'onOpenCard', 'onOpen', 'onUnfold', 'onOpenOverlay', 'onOpenSession', 'onOpenSettings', 'onOpenChronicle', 'onOpenPlugins', 'onOpenSkills', 'onOpenCanaries', 'onOpenProjects', 'onClose', 'onCloseNotes', 'onCancel', 'onBack', 'onNew', 'onViewLog', 'onRailInteract'])
const callbackWrites = name => /^on[A-Z]/.test(name) && !navigation.has(name)
const shared = new Set(['PageActionButton', 'PageActionInput', 'PageActionSelect', 'PageActionTextarea', 'PageActionFields', 'PageActionForm', 'Switch'])
const enrollment = new Set(['PairThisDevice.tsx', 'UserPassword.tsx'])
const literal = node => node && (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) ? node.text : null
const field = (node, name) => node && ts.isObjectLiteralExpression(node) ? node.properties.find(prop => ts.isPropertyAssignment(prop) && prop.name.getText() === name)?.initializer : null
function mutates(node, local) {
  if (!ts.isCallExpression(node)) return false
  const called = node.expression.getText().split('.').at(-1)
  if (writers.has(called) || (callbackWrites(called) && !local.has(called))) return true
  if (['setSetting', 'setSecret', 'saveSetting', 'saveSecret', 'writeSettings', 'writeSecrets', 'decideTheAsk'].includes(called)) return true
  if (called === 'store') return !readActions.has(literal(node.arguments[1]))
  if (called === 'devices') return !['list', 'tiers', 'network'].includes(literal(field(node.arguments[0], 'action')))
  if (['reply', 'call', 'ok'].includes(called)) {
    const type = literal(field(node.arguments[0], 'type'))
    if (type === 'mcp') return !['status', 'clients'].includes(literal(field(node.arguments[0], 'action')))
    return !readTypes.has(type)
  }
  return false
}
function scan(file, text) {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
  const local = new Map()
  function collect(node) {
    if (ts.isFunctionDeclaration(node) && node.name) local.set(node.name.text, node.body)
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) local.set(node.name.text, node.initializer)
    ts.forEachChild(node, collect)
  }
  collect(source)
  function writes(node, seen = new Set()) {
    if (!node) return false
    if (ts.isPropertyAccessExpression(node) && callbackWrites(node.name.text)) return true
    if (mutates(node, local)) return true
    if (ts.isIdentifier(node) && (writers.has(node.text) || (callbackWrites(node.text) && !local.has(node.text)))) return true
    if (ts.isIdentifier(node) && local.has(node.text) && !seen.has(node.text)) {
      const next = new Set(seen); next.add(node.text)
      if (writes(local.get(node.text), next)) return true
    }
    return ts.forEachChild(node, child => writes(child, seen) || undefined) === true
  }
  const gaps = []
  function walk(node, held = false) {
    const opening = ts.isJsxElement(node) ? node.openingElement : ts.isJsxSelfClosingElement(node) ? node : null
    let guarded = held
    if (opening) {
      const tag = opening.tagName.getText(source)
      if (tag === 'PageActionFields') guarded = true
      if (!shared.has(tag) && !guarded) {
        for (const attr of opening.attributes.properties) {
          if (!ts.isJsxAttribute(attr) || !['onClick', 'onChange', 'onKeyDown', 'onSubmit', 'onBlur', 'onInput'].includes(attr.name.getText(source))) continue
          if (attr.initializer && ts.isJsxExpression(attr.initializer) && writes(attr.initializer.expression)) {
            const at = source.getLineAndCharacterOfPosition(opening.getStart(source))
            gaps.push({ file, line: at.line + 1, start: opening.tagName.getStart(source), end: opening.tagName.end, close: ts.isJsxElement(node) ? { start: node.closingElement.tagName.getStart(source), end: node.closingElement.tagName.end } : null, tag, event: attr.name.getText(source) })
            break
          }
        }
      }
    }
    ts.forEachChild(node, child => walk(child, guarded))
  }
  walk(source)
  return gaps
}
function files(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(entry => entry.isDirectory() ? files(path.join(dir, entry.name)) : entry.name.endsWith('.tsx') ? [path.join(dir, entry.name)] : [])
}
const checked = files(root).filter(file => path.basename(file) !== 'PageActions.tsx' && !enrollment.has(path.basename(file)))
const switchText = fs.readFileSync(path.join(root, 'components/Switch.tsx'), 'utf8')
assert.ok(switchText.includes('<PageActionButton') && !switchText.includes('<button'), 'the shared switch bypasses the level helper')
const gaps = checked.flatMap(file => scan(file, fs.readFileSync(file, 'utf8')))
if (process.argv[2] === 'list') {
  console.log(JSON.stringify(gaps))
} else {
  assert.ok(checked.length > 50, 'the census did not walk the component tree')
  const direct = scan('probe.tsx', "function save(){ return reply({type:'input'}) } function Page(){ return <button onClick={save}>Send</button> }")
  assert.equal(direct.length, 1, 'the census missed a writing callback')
  assert.equal(scan('probe.tsx', "function Page(){ return <PageActionFields><button onClick={()=>store('notes','save')}>Save</button></PageActionFields> }").length, 0, 'the census ignores the shared guard')
  assert.equal(scan('probe.tsx', "function Page(){ return <button onClick={()=>reply({type:'models'})}>Read</button> }").length, 0, 'a read was called a write')
  const modelFile = path.join(root, 'components/ModelSelect.tsx')
  const modelText = fs.readFileSync(modelFile, 'utf8')
  const bare = modelText.replace(/<PageActionButton/g, '<button').replace(/<\/PageActionButton>/g, '</button>')
  assert.ok(scan(modelFile, bare).some(gap => gap.tag === 'button'), 'removing the model writer guard still reads green')
  assert.equal(scan('probe.tsx', "function Page({onMakeDirectory}){ return <input onKeyDown={onMakeDirectory}/> }").length, 1, 'an unfamiliar passed-in callback escapes the census')
  assert.equal(scan('probe.tsx', "function Page({onMakeDirectory}){ const create = onMakeDirectory; return <input onKeyDown={create}/> }").length, 1, 'a local alias hides a passed-in callback')
  assert.equal(scan('probe.tsx', "function Page(props){ const onMakeDirectory = props.onMakeDirectory; return <input onKeyDown={onMakeDirectory}/> }").length, 1, 'a same-name property alias hides a passed-in callback')
  assert.equal(scan('probe.tsx', "function Page({onOpenCard}){ return <button onClick={onOpenCard}/> }").length, 0, 'navigation is offered as a write')
  assert.equal(scan('probe.tsx', "function Page(){ return <PlainButton onClick={()=>reply({type:'input'})}>Send</PlainButton> }").length, 1, 'a custom component hides its unguarded writer')
  assert.deepEqual(gaps.map(gap => path.relative(root, gap.file) + ':' + gap.line + ' ' + gap.tag + '.' + gap.event), [], 'a writing control does not ask the shared level helper')
  console.log('PASS writing-control census: ' + checked.length + ' components, shared guards and unguarded controls discriminated')
}
module.exports = { scan }
