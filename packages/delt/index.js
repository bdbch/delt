'use strict'

const fs = require('node:fs')
const path = require('node:path')

const targets = {
  'darwin-arm64': 'darwin-arm64',
  'darwin-x64': 'darwin-x64',
  'linux-x64': 'linux-x64-gnu',
  'win32-x64': 'win32-x64-msvc',
}

// glibc builds report their runtime version. musl builds do not.
function isMusl() {
  return !process.report.getReport().header.glibcVersionRuntime
}

if (process.env.NAPI_RS_NATIVE_LIBRARY_PATH) {
  module.exports = require(process.env.NAPI_RS_NATIVE_LIBRARY_PATH)
} else {
  const platform = `${process.platform}-${process.arch}`
  const target = platform === 'linux-x64' && isMusl() ? 'linux-x64-musl' : targets[platform]
  const file = target && path.join(__dirname, `delt-native.${target}.node`)
  // Published packages ship no musl build. Only local musl builds provide that file.
  if (!file || !fs.existsSync(file)) throw new Error(`Delt has no native build for ${target ?? platform}.`)
  module.exports = require(file)
}
