'use strict'

const assert = require('node:assert/strict')
const { execFile, execFileSync } = require('node:child_process')
const fs = require('node:fs')
const http = require('node:http')
const os = require('node:os')
const path = require('node:path')
const { test } = require('node:test')
const { promisify } = require('node:util')

const exec = promisify(execFile)
const action = path.join(__dirname, 'index.js')
const cli = process.env.DELT_TEST_CLI || path.resolve(__dirname, '../target/debug/delt')
const fixtureRepo = 'test/fixture'
const names = 'abcdefgh'.split('')

function fixture(t) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'delt-test-'))
  t.after(() => fs.rmSync(scratch, { recursive: true, force: true }))
  const root = path.join(scratch, 'work')
  const bin = path.join(scratch, 'bin')
  const registry = path.join(scratch, 'registry.json')
  fs.mkdirSync(root)
  fs.mkdirSync(bin)
  const shim = path.join(bin, 'npm')
  fs.copyFileSync(path.join(__dirname, 'test-registry.js'), shim)
  fs.chmodSync(shim, 0o755)
  fs.copyFileSync(shim, path.join(bin, 'pnpm'))
  fs.chmodSync(path.join(bin, 'pnpm'), 0o755)
  const env = {
    ...process.env,
    HOME: scratch,
    PATH: `${bin}${path.delimiter}${process.env.PATH}`,
    DELT_TEST_REGISTRY: registry,
  }
  const write = (file, value) => {
    const destination = path.join(root, file)
    fs.mkdirSync(path.dirname(destination), { recursive: true })
    fs.writeFileSync(destination, typeof value === 'string' ? value : `${JSON.stringify(value, null, 2)}\n`)
  }
  const read = file => JSON.parse(fs.readFileSync(path.join(root, file), 'utf8'))
  const state = () => JSON.parse(fs.readFileSync(registry, 'utf8'))
  const updateRegistry = callback => {
    const data = state()
    callback(data)
    fs.writeFileSync(registry, JSON.stringify(data))
  }
  const packageDir = name => path.join(root, 'packages', name)
  const command = (...args) => execFileSync(cli, args, { cwd: root, env, encoding: 'utf8' })
  const from = (cwd, ...args) => execFileSync(cli, args, { cwd, env, encoding: 'utf8' })
  const git = (...args) => execFileSync('git', args, { cwd: root, env, encoding: 'utf8' }).trim()
  const check = () => JSON.parse(command('check', '--json'))
  const manifests = () => fs.readdirSync(path.join(root, '.delt/releases'))
  fs.writeFileSync(registry, JSON.stringify({ versions: {}, attempts: [], fail: [] }))
  return { scratch, root, env, write, read, state, updateRegistry, command, from, git, check, manifests, packageDir }
}

function workspace(f, options = {}) {
  f.write('package.json', { name: 'workspace', private: true, workspaces: ['packages/*'] })
  for (const name of names) {
    f.write(`packages/${name}/package.json`, {
      name: `@fixture/${name}`,
      version: name === 'b' ? '1.1.0' : '1.0.0',
      ...(name === 'g' && options.dependencies ? { dependencies: { '@fixture/a': '1.0.0' } } : {}),
    })
  }
  f.write('.delt/config.json', {
    configVersion: 2,
    packages: ['packages/*'],
    fixed: { core: ['@fixture/a', '@fixture/b', '@fixture/c'] },
    linked: { tools: ['@fixture/d', '@fixture/e'], ui: ['@fixture/g', '@fixture/h'] },
  })
  f.command('pre', 'enter', '--tag', 'beta', '--package', '@fixture/f')
  f.command('new', '-p', '@fixture/a:minor', '-p', '@fixture/d:patch', '-p', '@fixture/f:minor',
    '-p', '@fixture/g:patch', '--summary', 'Support previews')
}

test('writes package-owned changesets and prepares scoped releases', t => {
  const f = fixture(t)
  workspace(f)
  f.from(f.packageDir('f'), 'new', 'patch', '--summary', 'Fix preview')
  const release = f.check()
  assert.deepEqual(release.targets.map(plan => plan.target.name), ['core', 'tools', 'ui', '@fixture/f'])
  assert.deepEqual(release.targets[0].packages.map(pkg => pkg.version), ['1.2.0', '1.2.0', '1.2.0'])
  assert.throws(() => f.command('bump', '--package', '@fixture/a'), /Use `delt bump --group core`/)
  f.command('bump', '--package', '@fixture/f', '--dry-run')
  assert.equal(fs.existsSync(path.join(f.root, '.delt/releases')), false)
  f.command('bump', '--package', '@fixture/f')
  assert.equal(f.read('packages/f/package.json').version, '1.1.0-beta.1')
  assert.equal(f.read('packages/a/package.json').version, '1.0.0')
  assert.deepEqual(fs.readdirSync(path.join(f.packageDir('f'), '.delt/changesets')), [])
  assert.match(fs.readFileSync(path.join(f.packageDir('f'), 'CHANGELOG.md'), 'utf8'), /Support previews[\s\S]*Fix preview/)
  f.from(f.packageDir('f'), 'new', 'major', '--summary', 'Revise preview')
  f.command('bump', '--package', '@fixture/f')
  assert.equal(f.read('packages/f/package.json').version, '1.1.0-beta.2')
  f.command('pre', 'enter', 'rc', '--package', '@fixture/f')
  f.command('bump', '--package', '@fixture/f')
  assert.equal(f.read('packages/f/package.json').version, '1.1.0-rc.1')
  f.command('pre', 'exit', '--package', '@fixture/f')
  f.command('bump', '--package', '@fixture/f')
  assert.equal(f.read('packages/f/package.json').version, '1.1.0')
  f.command('bump', '--group', 'tools')
  const prepared = f.check().manifests
  assert.equal(prepared.length, 2)
  assert.throws(() => f.command('release', '--dry-run'), /Pass --manifest/)
  for (const { path: manifest } of prepared) assert.match(f.command('release', '--dry-run', '--manifest', manifest), /\(latest\)/)
  const soloManifest = prepared.find(release => release.manifest.target.name === '@fixture/f').path
  f.write('packages/f/package.json', { ...f.read('packages/f/package.json'), version: '9.0.0' })
  assert.throws(() => f.command('release', '--manifest', soloManifest), /approved name and version/)
  assert.deepEqual(f.state().attempts, [])
  f.write('packages/f/package.json', { ...f.read('packages/f/package.json'), version: '1.1.0' })
  f.command('pre', 'enter', 'beta', '-p', '@fixture/a')
  f.command('pre', 'enter', 'rc', '-p', '@fixture/g')
  const plans = f.check().targets
  assert.deepEqual(plans.find(plan => plan.target.name === 'core').packages.map(pkg => pkg.version), Array(3).fill('1.2.0-beta.1'))
  assert.deepEqual(plans.find(plan => plan.target.name === 'ui').packages.map(pkg => pkg.version), ['1.0.1-rc.1', '1.0.1'])
})

test('initializes a single package and migrates legacy changesets and counters', t => {
  const f = fixture(t)
  f.write('package.json', { name: 'solo', version: '1.0.0' })
  f.write('src/placeholder', '')
  f.from(path.join(f.root, 'src'), 'init', '--non-interactive')
  f.from(path.join(f.root, 'src'), 'new', 'patch', '--summary', 'Fix solo')
  assert.equal(f.check().targets[0].packages[0].version, '1.0.1')
  f.write('.delt/changesets/malformed.md', '---\nbump: surprise\n---\n\nBad bump\n')
  assert.throws(() => f.check(), /malformed\.md/)
  f.write('.delt/config.json', '{"fixed":{"duplicate":["solo"],"duplicate":["solo"]}}')
  assert.throws(() => f.check(), /config\.json.*Duplicate group/)

  const legacy = fixture(t)
  legacy.write('package.json', { name: 'root', workspaces: ['packages/*'] })
  legacy.write('packages/a/package.json', { name: 'a', version: '1.2.0-beta.2' })
  legacy.write('packages/b/package.json', { name: 'b', version: '1.0.0' })
  legacy.write('.delt/config.json', { preMode: [{ tag: 'beta', packages: ['a'] }] })
  legacy.write('.delt/pre.json', { pre_versions: { a: { tag: 'beta', count: 2 } } })
  legacy.write('.delt/mixed.md', '---\na: patch\nb: major\n---\n\nKeep this text.\n\nDetails.\n')
  legacy.write('.delt/releaseplan.txt', 'a\n')
  assert.throws(() => legacy.command('migrate'), /Publish or discard/)
  fs.unlinkSync(path.join(legacy.root, '.delt/releaseplan.txt'))
  assert.match(legacy.command('migrate', '--dry-run'), /packages\/a\/\.delt\/changesets\/mixed.md/)
  assert.equal(legacy.read('.delt/config.json').configVersion, undefined)
  legacy.command('migrate')
  assert.deepEqual(legacy.check().targets.map(plan => plan.packages[0].version), ['1.2.0-beta.3', '2.0.0'])
  assert.equal(fs.readFileSync(path.join(legacy.packageDir('a'), '.delt/changesets/mixed.md'), 'utf8'),
    '---\nbump: patch\n---\n\nKeep this text.\n\nDetails.\n')
})

test('schedules dependency updates with their owner and detects cycles', t => {
  const f = fixture(t)
  workspace(f, { dependencies: true })
  const ui = () => f.check().targets.find(plan => plan.target.name === 'ui')
  assert.match(ui().blockers.join('\n'), /Publish core first/)
  assert.equal(ui().dependencyUpdates[0].newRange, '1.2.0')
  f.command('bump', '--group', 'core')
  assert.equal(f.read('packages/g/package.json').dependencies['@fixture/a'], '1.0.0')
  assert.equal(ui().dependencyUpdates[0].newRange, '1.2.0')
  f.updateRegistry(state => { state.versions['@fixture/a'] = { '1.2.0': 'latest' } })
  assert.deepEqual(ui().blockers, [])

  const cycle = fixture(t)
  cycle.write('package.json', { name: 'root', packageManager: 'pnpm@11', workspaces: ['packages/*'] })
  cycle.write('packages/a/package.json', { name: 'a', version: '1.0.0', dependencies: { b: 'workspace:*' } })
  cycle.write('packages/b/package.json', { name: 'b', version: '1.0.0', dependencies: { a: 'workspace:*' } })
  cycle.command('init', '--non-interactive')
  cycle.command('new', '-p', 'a:minor', '-p', 'b:minor', '--summary', 'Change both packages')
  for (const plan of cycle.check().targets) assert.match(plan.blockers.join('\n'), /Unpublished dependency cycle/)
  cycle.updateRegistry(state => { state.versions.a = { '1.0.0': 'latest' } })
  assert.deepEqual(cycle.check().targets.find(plan => plan.target.name === 'b').blockers, [])
})

test('recovers interrupted prepares, skips used counters, and retries partial publishes', t => {
  const f = fixture(t)
  f.write('package.json', { name: 'root', workspaces: ['packages/*'] })
  f.write('packages/p/package.json', { name: 'p', version: '1.0.0', dependencies: { r: '^1.0.0' } })
  f.write('packages/q/package.json', { name: 'q', version: '1.0.0' })
  f.write('packages/r/package.json', { name: 'r', version: '1.0.0' })
  f.write('packages/s/package.json', { name: 's', version: '1.0.0' })
  f.write('packages/v/package.json', { name: 'v', private: true })
  f.write('.delt/config.json', { configVersion: 2, packages: ['packages/*'], linked: { pair: ['p', 'q'] } })

  // An unrelated package without a version does not block a scoped bump.
  f.from(f.packageDir('r'), 'new', 'patch', '--summary', 'Fix r')
  const changesets = path.join(f.packageDir('r'), '.delt/changesets')
  const [name] = fs.readdirSync(changesets)
  const content = fs.readFileSync(path.join(changesets, name), 'utf8')
  f.command('bump', '--package', 'r')
  assert.equal(f.read('packages/r/package.json').version, '1.0.1')

  // A changeset left behind by an interrupted prepare is not applied again.
  fs.writeFileSync(path.join(changesets, name), content)
  assert.equal(f.check().targets.some(plan => plan.target.name === 'r'), false)
  assert.throws(() => f.command('bump', '--package', 'r'), /No pending release for r/)
  assert.deepEqual(fs.readdirSync(changesets), [])
  assert.equal(f.read('packages/r/package.json').version, '1.0.1')

  // Returning to a tag continues after its highest used counter.
  f.command('pre', 'enter', 'beta', '--package', 's')
  f.from(f.packageDir('s'), 'new', 'patch', '--summary', 'Preview s')
  f.command('bump', '--package', 's')
  f.command('pre', 'enter', 'rc', '--package', 's')
  f.command('bump', '--package', 's')
  f.command('pre', 'enter', 'beta', '--package', 's')
  f.from(f.packageDir('s'), 'new', 'patch', '--summary', 'Preview s again')
  f.command('bump', '--package', 's')
  assert.equal(f.read('packages/s/package.json').version, '1.0.1-beta.2')

  // A retry only checks dependencies of versions that still need publishing.
  f.command('new', '-p', 'p:patch', '-p', 'q:patch', '--summary', 'Change the pair')
  f.command('bump', '--group', 'pair')
  const manifest = f.check().manifests.find(release => release.manifest.target.name === 'pair').path
  const blockers = () => JSON.parse(f.command('check', '--json', '--manifest', manifest)).blockers
  assert.match(blockers().join('\n'), /\br\b/)
  f.updateRegistry(state => { state.versions.p = { '1.0.1': 'latest' } })
  assert.deepEqual(blockers(), [])
  f.command('release', '--manifest', manifest)
  assert.deepEqual(f.state().attempts, ['q@1.0.1'])
})

async function githubFixture(t, f) {
  const pulls = []
  const statuses = new Map()
  const pullFiles = new Map()
  const remote = path.join(f.scratch, 'origin.git')
  f.git('init', '-b', 'main')
  f.git('config', 'user.name', 'Fixture')
  f.git('config', 'user.email', 'fixture@example.com')
  f.git('init', '--bare', remote)
  f.git('remote', 'add', 'origin', remote)
  f.git('add', '-A')
  f.git('commit', '-m', 'Initial workspace')
  f.git('push', '-u', 'origin', 'main')
  const server = http.createServer(async (request, response) => {
    try {
      const url = new URL(request.url, 'http://localhost')
      const route = url.pathname.replace(`/repos/${fixtureRepo}/`, '')
      let payload = ''
      for await (const chunk of request) payload += chunk
      const data = payload ? JSON.parse(payload) : {}
      let result
      if (route === 'pulls' && request.method === 'GET') {
        const head = url.searchParams.get('head')?.split(':')[1]
        result = pulls.filter(pr => pr.state === 'open' && (!head || pr.head.ref === head))
      } else if (route === 'pulls') {
        const head = { ref: data.head, repo: { full_name: fixtureRepo } }
        result = { ...data, head, base: { ref: data.base }, state: 'open', number: pulls.length + 1 }
        pulls.push(result)
      } else if (/^pulls\/\d+\/files$/.test(route)) {
        result = pullFiles.get(Number(route.split('/')[1])) || []
      } else if (route.startsWith('pulls/')) {
        result = Object.assign(pulls[Number(route.split('/')[1]) - 1], data)
      } else if (route.startsWith('commits/')) {
        result = pulls.filter(pr => pr.merge_commit_sha === route.split('/')[1])
      } else if (route.startsWith('statuses/')) {
        statuses.set(route.split('/')[1], data)
        result = data
      } else {
        throw new Error(`Unknown fixture route ${route}`)
      }
      for (const pr of pulls.filter(pr => pr.state === 'open')) {
        pr.head.sha = f.git('--git-dir', remote, 'rev-parse', `refs/heads/${pr.head.ref}`)
      }
      response.end(JSON.stringify(result))
    } catch (error) {
      response.statusCode = 500
      response.end(JSON.stringify({ message: error.message }))
    }
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  const env = {
    ...f.env,
    GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`,
    GITHUB_REPOSITORY: fixtureRepo,
    GITHUB_TOKEN: 'fixture',
    GITHUB_EVENT_NAME: 'workflow_dispatch',
    'INPUT_CHECK': `'${cli}' check --json`,
    'INPUT_VERSION': `'${cli}' bump`,
    'INPUT_RELEASE': `'${cli}' release`,
  }
  const run = () => exec(process.execPath, [action], { cwd: f.root, env, maxBuffer: 8 * 1024 * 1024 })
  const checkPull = (pr, files) => {
    const event = path.join(f.scratch, 'event.json')
    fs.writeFileSync(event, JSON.stringify({ pull_request: pr }))
    pullFiles.set(pr.number, files)
    return exec(process.execPath, [action], {
      cwd: f.root, env: { ...env, GITHUB_EVENT_NAME: 'pull_request_target', GITHUB_EVENT_PATH: event },
    })
  }
  const find = name => pulls.find(pr => pr.state === 'open' && pr.title.endsWith(` ${name}`))
  const merge = name => {
    const pr = find(name)
    assert.equal(statuses.get(pr.head.sha)?.state, 'success', pr.body)
    f.git('switch', 'main')
    f.git('fetch', 'origin', pr.head.ref)
    assert.equal(f.git('rev-parse', 'FETCH_HEAD^'), f.git('rev-parse', 'HEAD'))
    f.git('merge', '--no-ff', 'FETCH_HEAD', '-m', `Merge release #${pr.number}`)
    pr.state = 'closed'
    pr.merged_at = new Date().toISOString()
    pr.merge_commit_sha = f.git('rev-parse', 'HEAD')
    f.git('push', 'origin', 'main')
    return pr
  }
  return { run, checkPull, pulls, statuses, find, merge }
}

test('Action reconciles four release PRs and resumes merged manifests in order', async t => {
  const f = fixture(t)
  workspace(f, { dependencies: true })
  const github = await githubFixture(t, f)
  await github.run()
  assert.equal(github.pulls.length, 4)
  assert.equal(github.statuses.get(github.find('ui').head.sha).state, 'failure')
  assert.match(github.find('ui').body, /Publish core first/)
  const regularPr = { number: 10, head: { ref: 'feature', sha: 'feature-sha', repo: { full_name: 'fork/fixture' } } }
  await github.checkPull(regularPr, [{ filename: 'packages/a/.delt/changesets/new.md' }])
  assert.equal(github.statuses.get(regularPr.head.sha).state, 'success')
  await github.checkPull(regularPr, [{ filename: '.delt/releases/manifest.json' }])
  assert.equal(github.statuses.get(regularPr.head.sha).state, 'failure')
  await github.checkPull(github.find('ui'), [])
  assert.equal(github.statuses.get(github.find('ui').head.sha).state, 'failure')
  const oldUiHead = github.find('ui').head.sha
  github.merge('@fixture/f')
  f.updateRegistry(state => { state.fail = ['@fixture/f@1.1.0-beta.1'] })
  await assert.rejects(github.run(), /Remaining versions: @fixture\/f@1.1.0-beta.1/)
  assert.notEqual(github.find('ui').head.sha, oldUiHead)
  github.merge('core')
  f.updateRegistry(state => { state.fail = ['@fixture/b@1.2.0'] })
  await assert.rejects(github.run(), /Remaining versions: @fixture\/b@1.2.0, @fixture\/c@1.2.0/)
  assert.deepEqual(Object.keys(f.state().versions), ['@fixture/f', '@fixture/a'])
  assert.equal(f.state().versions['@fixture/f']['1.1.0-beta.1'], 'beta')
  f.updateRegistry(state => { state.fail = [] })
  await github.run()
  assert.deepEqual(f.state().attempts, [
    '@fixture/f@1.1.0-beta.1', '@fixture/f@1.1.0-beta.1',
    '@fixture/a@1.2.0', '@fixture/b@1.2.0', '@fixture/b@1.2.0', '@fixture/c@1.2.0',
  ])
  assert.equal(github.statuses.get(github.find('ui').head.sha).state, 'success')
  assert.equal(github.find('tools').state, 'open')
  assert.equal(f.manifests().length, 2)
  await github.run()
  assert.equal(f.state().attempts.length, 6)
})

test('Action holds a newer manifest when an older release of that package fails', async t => {
  const f = fixture(t)
  f.write('package.json', { name: 'solo', version: '1.0.0' })
  f.command('init', '--non-interactive')
  f.command('pre', 'enter', 'beta')
  f.command('new', 'minor', '--summary', 'First beta')
  const github = await githubFixture(t, f)
  await github.run()
  github.merge('solo')

  f.updateRegistry(state => { state.fail = ['solo@1.1.0-beta.1'] })
  f.command('new', 'patch', '--summary', 'Second beta')
  f.git('add', '-A')
  f.git('commit', '-m', 'Second beta changeset')
  f.git('push', 'origin', 'main')
  await assert.rejects(github.run(), /Remaining versions: solo@1.1.0-beta.1/)
  github.merge('solo')
  await assert.rejects(github.run(), /waits for an older release/)
  assert.equal(f.state().attempts.includes('solo@1.1.0-beta.2'), false)

  f.updateRegistry(state => { state.fail = [] })
  await github.run()
  assert.deepEqual(f.state().attempts.slice(-2), ['solo@1.1.0-beta.1', 'solo@1.1.0-beta.2'])
})
