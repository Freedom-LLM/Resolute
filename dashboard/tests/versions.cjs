const fs = require('node:fs')
const path = require('node:path')

const file = path.join(__dirname, '../../crates/resolute/VERSION')

function numbers(version) {
  const release = String(version).split('-')[0]
  const parts = release.split('.')
  const [major, minor, patch] = parts.map(Number)
  if (parts.length !== 3 || ![major, minor, patch].every(Number.isInteger)) {
    throw new Error(`${file} holds ${JSON.stringify(version)}, which is not MAJOR.MINOR.PATCH with an optional -suffix. Whoever cut the version fixes that file; the page runners build every other version from it.`)
  }
  return { major, minor, patch }
}

const running = fs.readFileSync(file, 'utf8').trim()
numbers(running)

function newer(version = running) {
  const { major, minor } = numbers(version)
  return `${major}.${minor + 1}.0`
}

function older(version = running) {
  const { major, minor, patch } = numbers(version)
  if (patch > 0) return `${major}.${minor}.${patch - 1}`
  if (minor > 0) return `${major}.${minor - 1}.0`
  if (major > 0) return `${major - 1}.9.0`
  throw new Error(`${file} holds ${version}, and there is no release older than 0.0.0 for a runner to stand in for.`)
}

module.exports = { running, newer, older, numbers }
