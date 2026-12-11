'use strict'

const { exec } = require('node:child_process')
const { createHash } = require('node:crypto')
const { appendFile, chmod, mkdir, readFile, writeFile } = require('node:fs/promises')
const path = require('node:path')
const { promisify } = require('node:util')

const execAsync = promisify(exec)

const OWNER = 'github-actions[bot]'
const EMAIL = '41898282+github-actions[bot]@users.noreply.github.com'

function getInput(name, fallback = '') {
  const key = `INPUT_${name.toUpperCase().replaceAll(' ', '_')}`
  return process.env[key] || fallback
}

function setOutput(name, value) {
  const outputFile = process.env.GITHUB_OUTPUT
  if (!outputFile) return

  const serialized = typeof value === 'string' ? value : JSON.stringify(value)
  return appendFile(outputFile, `${name}<<DELT_OUTPUT\n${serialized}\nDELT_OUTPUT\n`)
}

function info(message) {
  console.log(`::notice::${message}`)
}

function shellQuote(value) {
  if (process.platform === 'win32') return `"${value.replaceAll('"', '\\"')}"`
  return `'${value.replaceAll("'", "'\\''")}'`
}

async function run(command, cwd, env = {}) {
  info(`Running: ${command}`)

  try {
    const result = await execAsync(command, {
      cwd,
      env: { ...process.env, ...env },
      maxBuffer: 10 * 1024 * 1024,
      shell: process.platform === 'win32' ? process.env.ComSpec || 'cmd.exe' : process.env.SHELL || '/bin/sh',
    })
    if (result.stdout) process.stdout.write(result.stdout)
    if (result.stderr) process.stderr.write(result.stderr)
    return { ...result, exitCode: 0 }
  } catch (error) {
    if (error.stdout) process.stdout.write(error.stdout)
    if (error.stderr) process.stderr.write(error.stderr)
    throw error
  }
}

function apiUrl(pathname) {
  return `${process.env.GITHUB_API_URL || 'https://api.github.com'}${pathname}`
}

async function githubRequest(pathname, token, options = {}) {
  const response = await fetch(apiUrl(pathname), {
    ...options,
    headers: {
      Accept: 'application/vnd.github+json',
      Authorization: `Bearer ${token}`,
      'X-GitHub-Api-Version': '2022-11-28',
      'Content-Type': 'application/json',
      ...options.headers,
    },
  })

  const text = await response.text()
  const data = text ? JSON.parse(text) : null
  if (!response.ok) {
    throw new Error(`GitHub API ${options.method || 'GET'} ${pathname} failed (${response.status}): ${data?.message || text}`)
  }
  return data
}

function repositoryParts() {
  const repository = process.env.GITHUB_REPOSITORY
  if (!repository || !repository.includes('/')) {
    throw new Error('GITHUB_REPOSITORY must be set to owner/name')
  }
  return repository.split('/', 2)
}

async function findVersionPullRequest(token, repository, baseBranch, branch) {
  const [owner] = repositoryParts()
  const query = new URLSearchParams({
    base: baseBranch,
    head: `${owner}:${branch}`,
    state: 'open',
  })
  const pullRequests = await githubRequest(`/repos/${repository}/pulls?${query}`, token)
  return pullRequests[0]
}

function extractAddedLines(diffOutput) {
  let insideHunk = false

  return diffOutput
    .split('\n')
    .filter((line) => {
      if (line.startsWith('@@')) {
        insideHunk = true
        return false
      }
      return insideHunk && line.startsWith('+')
    })
    .map((line) => line.slice(1))
    .join('\n')
    .trim()
}

function stripChangelogHeader(content) {
  const match = content.match(/^#\s*changelog\s*\n+/i)
  return match ? content.slice(match[0].length) : content
}

function demoteHeadings(content, levels = 1) {
  return content.replace(/^(#{1,6})(?=\s)/gm, (heading) => {
    return '#'.repeat(Math.min(6, heading.length + levels))
  })
}

async function extractChangelogFromDiff(cwd) {
  const nameOnlyDiff = await run('git diff HEAD~1 --name-only --diff-filter=AM --relative -- .', cwd)
  const changedFiles = nameOnlyDiff.stdout
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)

  const rootChangelogs = changedFiles.filter((f) => f === 'CHANGELOG.md')
  const packageChangelogs = changedFiles.filter((f) => f.endsWith('/CHANGELOG.md'))

  if (rootChangelogs.length > 0) {
    const diff = await run('git diff HEAD~1 -- CHANGELOG.md', cwd)
    return demoteHeadings(stripChangelogHeader(extractAddedLines(diff.stdout)), 1)
  }

  if (packageChangelogs.length > 0) {
    const sections = []
    for (const file of packageChangelogs) {
      const diff = await run(`git diff HEAD~1 -- ${shellQuote(file)}`, cwd)
      const content = stripChangelogHeader(extractAddedLines(diff.stdout))
      if (!content) continue

      const dir = path.dirname(file)
      let packageName
      try {
        const pkgJson = await readFile(path.join(cwd, dir, 'package.json'), 'utf8')
        packageName = JSON.parse(pkgJson).name
      } catch {
        packageName = path.basename(dir)
      }

      sections.push(`### ${packageName}\n\n${demoteHeadings(content, 2)}`)
    }
    return sections.join('\n\n')
  }

  return ''
}

const PR_INTRO = 'This PR was opened by the [Delt Release](https://github.com/bdbch/delt) GitHub action. When you\'re ready to do a release, you can merge this and the new versions will be published.'

function generatePullRequestBody(changelogContent) {
  if (!changelogContent || !changelogContent.trim()) {
    return 'This PR was created automatically by Delt.'
  }
  return `${PR_INTRO}\n\n---\n\n## Release Notes\n\n${changelogContent}`
}

async function createOrUpdatePullRequest({ token, repository, baseBranch, branch, title, body }) {
  const existing = await findVersionPullRequest(token, repository, baseBranch, branch)
  if (existing) {
    await githubRequest(`/repos/${repository}/pulls/${existing.number}`, token, {
      body: JSON.stringify({ title, body }),
      headers: { 'Content-Type': 'application/json' },
      method: 'PATCH',
    })
    return existing.number
  }

  const pullRequest = await githubRequest(`/repos/${repository}/pulls`, token, {
    body: JSON.stringify({ base: baseBranch, body, head: branch, title }),
    headers: { 'Content-Type': 'application/json' },
    method: 'POST',
  })
  return pullRequest.number
}

async function configureNpmAuth() {
  const token = process.env.NPM_TOKEN
  if (!token) return

  const npmrc = path.join(process.env.HOME || process.cwd(), '.npmrc')
  await mkdir(path.dirname(npmrc), { recursive: true })
  const authLine = '//registry.npmjs.org/:_authToken='
  let existing = ''
  try {
    existing = await readFile(npmrc, 'utf8')
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
  }
  const withoutRegistryTokens = existing
    .split('\n')
    .filter((line) => !line.trim().startsWith(authLine))
    .filter((line, index, lines) => index < lines.length - 1 || line.trim())
  await writeFile(npmrc, `${withoutRegistryTokens.join('\n')}\n${authLine}${token}\n`, { mode: 0o600 })
  await chmod(npmrc, 0o600)
}

const MERGE_CHECK = 'Delt / release plan'

async function postMergeCheck(repository, token, head, blockers) {
  await githubRequest(`/repos/${repository}/statuses/${head}`, token, {
    method: 'POST',
    body: JSON.stringify({
      state: blockers.length ? 'failure' : 'success',
      context: MERGE_CHECK,
      description: (blockers[0] || 'Delt release checks passed.').slice(0, 140),
    }),
  })
}

async function checkRegularPullRequest(repository, token) {
  const { pull_request: pr } = JSON.parse(await readFile(process.env.GITHUB_EVENT_PATH, 'utf8'))
  const prefix = getInput('branch', 'delt-release')
  if (pr.head.repo?.full_name === repository && pr.head.ref.startsWith(`${prefix}/`)) return

  const cwd = path.posix.normalize(getInput('cwd', '.').replaceAll('\\', '/'))
  const directory = path.posix.join(cwd, '.delt/releases') + '/'
  const blockers = []
  for (let page = 1; ; page += 1) {
    const files = await githubRequest(`/repos/${repository}/pulls/${pr.number}/files?per_page=100&page=${page}`, token)
    if (files.some(file => [file.filename, file.previous_filename].some(name => name?.startsWith(directory)))) {
      blockers.push('Only a Delt release pull request can change release manifests.')
      break
    }
    if (files.length < 100) break
  }
  await postMergeCheck(repository, token, pr.head.sha, blockers)
}

function hash(value) {
  return createHash('sha256').update(value).digest('hex').slice(0, 20)
}

function branchFor(prefix, target) {
  const slug = target.name.toLowerCase().replace(/[^a-z0-9-]+/g, '-').replace(/^-|-$/g, '').slice(0, 32)
  return `${prefix}/${target.kind}-${slug || 'release'}-${hash(target.name)}`
}

function jsonOutput(stdout) {
  const line = stdout.trim().split('\n').reverse().find(line => line.startsWith('{'))
  if (!line) throw new Error('Delt returned no JSON. Use a v2 CLI for the check command.')
  return JSON.parse(line)
}

function lines(stdout) {
  return stdout.trim().split('\n').filter(Boolean)
}

async function manifestAdded(cwd, revision, directory) {
  // -z keeps Git from quoting paths with special characters.
  const result = await run(`git diff -z --name-only --diff-filter=A ${revision}^ ${revision} -- ${shellQuote(directory)}`, cwd)
  return result.stdout.split('\0').filter(file => file.endsWith('.json'))
}

async function manifestMatchesBase(cwd, revision, file, base) {
  const content = await run(`git show ${shellQuote(`${revision}:${file}`)}`, cwd)
  return JSON.parse(content.stdout).baseCommit === base
}

async function mergedReleases({ cwd, gitRoot, repository, token, base, baseBranch, branchPrefix, directory }) {
  const changes = await run(`git log --first-parent --diff-merges=first-parent --reverse --format=%H --diff-filter=A --no-patch ${base} -- ${shellQuote(directory)}`, gitRoot)
  const tags = await run("git ls-remote --tags origin 'refs/tags/delt-published/*'", cwd)
  const completed = new Set(lines(tags.stdout).map(line => line.split('/').at(-1)))
  const releases = []
  for (const commit of lines(changes.stdout)) {
    const files = await manifestAdded(gitRoot, commit, directory)
    if (files.length === 0 || files.every(file => completed.has(path.basename(file, '.json')))) continue
    if (files.length !== 1) throw new Error(`Commit ${commit} introduced several Delt manifests.`)
    const [file] = files
    const { stdout } = await run(`git show ${shellQuote(`${commit}:${file}`)}`, cwd)
    const manifest = JSON.parse(stdout)
    if (path.basename(file, '.json') !== manifest.id || !/^[a-f0-9-]+$/.test(manifest.id)) {
      throw new Error(`Invalid Delt manifest ID in ${file}.`)
    }
    const branch = branchFor(branchPrefix, manifest.target)
    const pulls = await githubRequest(`/repos/${repository}/commits/${commit}/pulls`, token)
    const merged = pulls.find(pr => pr.base.ref === baseBranch && pr.head.ref === branch
      && pr.head.repo?.full_name === repository && pr.merge_commit_sha === commit && pr.merged_at)
    if (!merged) throw new Error(`No merged Delt release PR found for ${file} at ${commit}.`)
    if (manifest.baseCommit !== (await run(`git rev-parse ${commit}^`, cwd)).stdout.trim()) {
      throw new Error(`Release PR #${merged.number} was merged from a stale base.`)
    }
    releases.push({ commit, file, manifest })
  }
  return releases
}

async function drainReleases(options, releases) {
  const { cwd, gitRoot, prePublish, releaseCommand } = options
  const blockedPackages = new Set()
  const errors = []
  const published = []
  for (const { commit, file, manifest } of releases) {
    const names = manifest.packages.map(item => item.name)
    if (names.some(name => blockedPackages.has(name))) {
      names.forEach(name => blockedPackages.add(name))
      errors.push(`Manifest ${manifest.id} waits for an older release of the same package.`)
      continue
    }
    try {
      await run(`git checkout --detach ${commit}`, cwd)
      const manifestPath = path.relative(cwd, path.join(gitRoot, file))
      const check = jsonOutput((await run(`${options.checkCommand} --manifest ${shellQuote(manifestPath)}`, cwd)).stdout)
      if (check.blockers.length) throw new Error(check.blockers.join('\n'))
      if (prePublish) {
        await run(prePublish, cwd, { DELT_MANIFEST: manifestPath })
      }
      await run(`${releaseCommand} --manifest ${shellQuote(manifestPath)}`, cwd, { DELT_PUBLISH_RECEIPTS: '0' })
      const receipt = `refs/tags/delt-published/${manifest.id}`
      await run(`git push origin ${commit}:${receipt}`, cwd)
      published.push(manifest.id)
    } catch (error) {
      names.forEach(name => blockedPackages.add(name))
      errors.push(`Manifest ${manifest.id}: ${error.message}`)
    } finally {
      // The checkout was clean before draining. Drop pre-publish output so it cannot reach a release commit.
      await run('git reset --hard --quiet && git clean -ffd --quiet', gitRoot)
    }
  }
  return { published, errors }
}

async function listReleasePulls({ token, repository, baseBranch, branchPrefix }) {
  const pulls = []
  for (let page = 1; ; page += 1) {
    const batch = await githubRequest(
      `/repos/${repository}/pulls?${new URLSearchParams({ base: baseBranch, state: 'open', per_page: 100, page })}`, token,
    )
    pulls.push(...batch.filter(pr => pr.head.repo?.full_name === repository && pr.head.ref.startsWith(`${branchPrefix}/`)))
    if (batch.length < 100) return pulls
  }
}

async function updateLockfile(cwd) {
  const custom = getInput('lockfile')
  if (custom) {
    await run(custom, cwd)
    return
  }
  const commands = [
    ['pnpm-lock.yaml', 'pnpm install --lockfile-only --ignore-scripts'],
    ['package-lock.json', 'npm install --package-lock-only --ignore-scripts'],
    ['yarn.lock', 'yarn install --mode=update-lockfile'],
    ['bun.lock', 'bun install --lockfile-only --ignore-scripts'],
  ]
  for (const [file, command] of commands) {
    if ((await run(`git ls-files -- ${file}`, cwd)).stdout.trim()) {
      await run(command, cwd)
      return
    }
  }
}

async function reconcile(options, targets) {
  const { cwd, gitRoot, token, repository, base, baseBranch, branchPrefix, directory, checkCommand, versionCommand } = options
  const pulls = await listReleasePulls(options)
  const active = new Set()
  const numbers = []
  for (const target of targets) {
    const branch = branchFor(branchPrefix, target.target)
    active.add(branch)
    const old = pulls.find(pr => pr.head.ref === branch)
    const remoteRef = `refs/heads/${branch}`
    const remote = (await run(`git ls-remote origin ${shellQuote(remoteRef)}`, cwd)).stdout.trim().split(/\s/)[0]
    let head = remote
    let file
    if (old && head && old.head.sha === head && /^[a-f0-9]{40,64}$/.test(head)) {
      await run(`git fetch --no-tags origin ${shellQuote(remoteRef)}`, cwd)
      const parent = (await run(`git rev-parse ${head}^`, cwd)).stdout.trim()
      if (parent === base) [file] = await manifestAdded(gitRoot, head, directory)
      // A rebased release PR keeps a manifest for the old base. Regenerate it instead.
      if (file && !(await manifestMatchesBase(gitRoot, head, file, base))) file = undefined
    }
    let body
    if (file) {
      await run(`git checkout --detach ${head}`, cwd)
    } else {
      await run(`git checkout --detach ${base}`, cwd)
      const selector = target.target.kind === 'group' ? '--group' : '--package'
      await run(`${versionCommand} ${selector} ${shellQuote(target.target.name)}`, cwd)
      await updateLockfile(cwd)
      await run('git add -A', cwd)
      await run(`git commit -m ${shellQuote(getInput('commit-message', 'chore: version packages'))}`, cwd)
      head = (await run('git rev-parse HEAD', cwd)).stdout.trim()
      const added = await manifestAdded(gitRoot, head, directory)
      if (added.length !== 1) throw new Error(`Expected one manifest for ${target.target.name}.`)
      file = added[0]
      body = generatePullRequestBody(await extractChangelogFromDiff(cwd))
    }
    const manifestPath = path.relative(cwd, path.join(gitRoot, file))
    const check = jsonOutput((await run(`${checkCommand} --manifest ${shellQuote(manifestPath)}`, cwd)).stdout)
    if (check.manifest.baseCommit !== base || branchFor(branchPrefix, check.manifest.target) !== branch) {
      throw new Error(`Release plan for ${target.target.name} does not match the base or target.`)
    }
    await requireCurrentBase(options)
    if (head !== remote) {
      await run(`git push ${shellQuote(`--force-with-lease=${remoteRef}:${remote}`)} origin ${head}:${shellQuote(remoteRef)}`, cwd)
    }
    const blockers = [...new Set([...target.blockers, ...check.blockers])]
    await postMergeCheck(repository, token, head, blockers)
    const existingBody = old?.body?.split('\n\n## Release blockers')[0]
    const notes = body ?? existingBody ?? generatePullRequestBody('')
    const number = await createOrUpdatePullRequest({
      token, repository, baseBranch, branch,
      title: `${getInput('pr-title', 'chore: release')} ${target.target.name}`,
      body: blockers.length ? `${notes}\n\n## Release blockers\n\n${blockers.map(blocker => `- ${blocker}`).join('\n')}` : notes,
    })
    numbers.push(number)
  }
  await requireCurrentBase(options)
  for (const pr of pulls) {
    if (!active.has(pr.head.ref)) {
      await githubRequest(`/repos/${repository}/pulls/${pr.number}`, token, { method: 'PATCH', body: JSON.stringify({ state: 'closed' }) })
    }
  }
  return numbers
}

async function requireCurrentBase({ cwd, baseBranch, base }) {
  const current = (await run(`git ls-remote origin ${shellQuote(`refs/heads/${baseBranch}`)}`, cwd)).stdout.trim().split(/\s/)[0]
  if (current !== base) throw new Error(`Base branch ${baseBranch} moved. Re-run Delt against the latest commit.`)
}

async function main() {
  const event = process.env.GITHUB_EVENT_NAME
  if (event && !['push', 'workflow_dispatch', 'schedule', 'pull_request_target'].includes(event)) return
  const token = getInput('github-token', process.env.GITHUB_TOKEN)
  if (!token) throw new Error('A GitHub token is required. Pass github-token or set GITHUB_TOKEN.')
  const repository = process.env.GITHUB_REPOSITORY
  if (!repository) throw new Error('GITHUB_REPOSITORY must be set to owner/name')
  if (event === 'pull_request_target') {
    await checkRegularPullRequest(repository, token)
    return
  }
  const cwd = path.resolve(getInput('cwd', '.'))
  const gitRoot = (await run('git rev-parse --show-toplevel', cwd)).stdout.trim()
  if ((await run('git status --porcelain', gitRoot)).stdout.trim()) {
    throw new Error('Delt needs a clean checkout before reconciling release branches.')
  }
  const config = JSON.parse(await readFile(path.join(cwd, '.delt/config.json'), 'utf8'))
  const baseBranch = getInput('base-branch', config.baseBranch || 'main')
  if (event === 'push' && process.env.GITHUB_REF !== `refs/heads/${baseBranch}`) return
  await run(`git check-ref-format ${shellQuote(`refs/heads/${baseBranch}`)}`, cwd)
  const original = (await run('git rev-parse HEAD', cwd)).stdout.trim()
  const gitDirectory = path.relative(gitRoot, cwd).split(path.sep).join('/')
  const branchPrefix = `${getInput('branch', 'delt-release')}/${hash(`${baseBranch}\n${gitDirectory}`)}`
  await run(`git check-ref-format ${shellQuote(`refs/heads/${branchPrefix}/target`)}`, cwd)
  const directory = [gitDirectory, '.delt/releases'].filter(Boolean).join('/')
  await run(`git fetch --no-tags origin ${shellQuote(`refs/heads/${baseBranch}`)}`, cwd)
  const base = (await run('git rev-parse FETCH_HEAD', cwd)).stdout.trim()
  if (getInput('setup-git-user', 'true') === 'true') {
    await run(`git config user.name ${shellQuote(OWNER)} && git config user.email ${shellQuote(EMAIL)}`, cwd)
  }
  await configureNpmAuth()
  const options = {
    cwd, gitRoot, token, repository, base, baseBranch, branchPrefix, directory,
    checkCommand: getInput('check', 'pnpm exec delt check --json'),
    versionCommand: getInput('version', 'pnpm exec delt bump'),
    releaseCommand: getInput('release', 'pnpm exec delt release'),
    prePublish: getInput('pre-publish'),
  }
  try {
    await run(`git checkout --detach ${base}`, cwd)
    const releases = await mergedReleases(options)
    const { published, errors } = await drainReleases(options, releases)
    await run(`git checkout --detach ${base}`, cwd)
    const { targets } = jsonOutput((await run(options.checkCommand, cwd)).stdout)
    const numbers = await reconcile(options, targets)
    await setOutput('published', String(published.length > 0))
    await setOutput('manifest-ids', published)
    await setOutput('has-release', String(releases.length > 0 || targets.length > 0))
    await setOutput('pull-request-numbers', numbers)
    if (errors.length) throw new Error(errors.join('\n'))
  } finally {
    await run(`git checkout --detach ${original}`, cwd)
  }
}

if (require.main === module) {
  main().catch((error) => {
    console.error(`::error::${error.stack || error.message}`)
    process.exitCode = 1
  })
}

module.exports = { getInput, shellQuote, extractAddedLines, stripChangelogHeader, demoteHeadings, extractChangelogFromDiff, generatePullRequestBody }
