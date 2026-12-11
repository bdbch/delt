#!/usr/bin/env node
'use strict'

const fs = require('node:fs')

const [action, ...args] = process.argv.slice(2)
const file = process.env.DELT_TEST_REGISTRY
const state = JSON.parse(fs.readFileSync(file, 'utf8'))

if (action === 'view') {
  const spec = args[0]
  const at = spec.lastIndexOf('@')
  const name = spec.slice(0, at)
  const range = spec.slice(at + 1)
  const accepts = version => {
    if (version === range || range === '*') return true
    const [major, minor] = version.split('.')
    return (range.startsWith('^') && range.slice(1).startsWith(`${major}.`) ||
      range.startsWith('~') && range.slice(1).startsWith(`${major}.${minor}.`)) &&
      version.localeCompare(range.slice(1), undefined, { numeric: true }) >= 0
  }
  const versions = Object.keys(state.versions[name] || {}).filter(accepts)
  if (versions.length === 0) {
    console.log(JSON.stringify({ error: { code: 'E404' } }))
    process.exitCode = 1
  } else {
    console.log(JSON.stringify(versions))
  }
} else if (action === 'publish') {
  const { name, version } = JSON.parse(fs.readFileSync('package.json', 'utf8'))
  const tag = args[args.indexOf('--tag') + 1]
  const attempt = `${name}@${version}`
  state.attempts.push(attempt)
  if (state.fail.includes(attempt)) {
    fs.writeFileSync(file, JSON.stringify(state))
    console.error(`Fixture refused ${attempt}`)
    process.exitCode = 1
  } else if (state.versions[name]?.[version]) {
    console.error(`Fixture received duplicate publish of ${attempt}`)
    process.exitCode = 1
  } else {
    state.versions[name] ??= {}
    state.versions[name][version] = tag
    fs.writeFileSync(file, JSON.stringify(state))
  }
} else {
  throw new Error(`Unexpected fixture npm command: ${action}`)
}
