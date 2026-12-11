'use strict'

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
  if (!target) throw new Error(`Delt has no native build for ${platform}.`)
  module.exports = require(`./delt-native.${target}.node`)
}
