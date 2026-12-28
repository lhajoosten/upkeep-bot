import { execFileSync } from 'node:child_process'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { gitEnvironment } from '../release-provider/src/git.ts'
import { fetchSourceHead } from '../release-provider/src/source/lifecycle.ts'
import { sourceRelease } from '../release-provider/src/source/remote.ts'
import { git } from '../release-provider/src/controller/local.ts'
import { verifyGeneratedTree } from '../release-provider/src/controller/cycle.ts'
import { requireSourceMainRule } from '../release-provider/src/source/job-context.ts'
import { sourceRefs, sourceCheckoutOrigin } from '../release-provider/src/source/lifecycle.ts'
import { preparePilotCommit, pushNewSourceProposal } from '../release-provider/src/source/proposal.ts'
import { requirePublishedSourceBoundary } from '../release-provider/src/source/self-consumer.ts'

export const repository = 'lhajoosten/upkeep-bot'
export const identity = '03ca10fc-3610-4ac7-8a2c-165105913f5a'
const ref = 'refs/heads/release/next'
const list = '/pulls?state=open&head=release%2Fnext'

export function checkJob(env, source, publication = false) {
  const forge = env.TSS_FORGE_URL
  if (!forge || forge !== env.DRAFT_FORGE || !/^https?:\/\/[a-z0-9.-]+(:\d+)?\/api\/v1\/?$/i.test(forge)
    || new URL(forge).hostname.replace(/\.$/, '') === 'source.tanstack.com'
    || env.TSS_REPO !== repository || !env.TANSTACK_SOURCE_JOB_ID
    || env.TANSTACK_SOURCE_SHA !== source || env.DRAFT_HEAD !== source
    || env.DRAFT_TRUST !== 'protected' || env.DRAFT_REF !== 'refs/heads/main'
    || (env.DRAFT_EVENT !== 'manual' && !(publication && env.DRAFT_EVENT === 'push')) || !env.TSS_TOKEN || env.ROLLING_RELEASE_SOURCE_APP_SECRET
    || /^(tsi_|tsp_|tsk_|gfp_|gfa_)/.test(env.TSS_TOKEN)) throw Error('Expected the protected Source draft job')
  return forge.replace(/\/$/, '') + '/repos/' + repository
}

export function checkDraft(pr, plan, head, title) {
  if (!Number.isSafeInteger(pr.number) || pr.number < 1 || pr.state !== 'open' || pr.draft !== true
    || pr.author !== 'tanstack-source' || pr.headRepo !== repository || pr.base !== 'main'
    || pr.head !== 'release/next' || pr.baseSha !== plan.source || pr.headSha !== head
    || pr.title !== title || pr.body !== plan.review.markdown || pr.autoMerge) {
    throw Error('Existing release proposal does not match the reviewed draft')
  }
  return pr.number
}

export async function native(url, path, body) {
  const write = path === '/pulls' || path === '/releases'
  if (write !== Boolean(body) || (!write && !['', '/ci/rules', '/tag-rules'].includes(path)
    && !/^\/releases\/tags\/v\d+\.\d+\.\d+$/.test(path))) throw Error('Invalid native route')
  const response = await fetch(url + path, {
    method: body ? 'POST' : 'GET', redirect: 'error', signal: AbortSignal.timeout(10000),
    headers: { authorization: 'Bearer ' + process.env.TSS_TOKEN, 'content-type': 'application/json' },
    ...(body ? { body: JSON.stringify(body) } : {}),
  }).catch(() => { throw Error('Source job transport unavailable') })
  if (response.status === 404 && path.startsWith('/releases/tags/')) return null
  if (!response.ok) throw Error('Protected Source request failed, HTTP ' + response.status)
  return response.json()
}

async function openDraft(read) {
  const page = await read(list)
  if (!Array.isArray(page.items) || page.items.length > 1 || page.next !== null) throw Error('Ambiguous proposal history')
  if (!page.items.length) return null
  return read('/pulls/' + page.items[0].number)
}

export async function buildHead(root, plan, title) {
  const { source, files } = plan
  const { head } = await preparePilotCommit({ root, source, title, files, author: 'Rolling Release CI' })
  return plan.baseline === landing ? retainPrevious(root, head, source, title) : head
}

// A maintainer can advance the existing proposal without rewriting its history.
// Rebuild both trees. Never take generated content from a PR or execute its code.
export async function verifyRefresh(root, current, expected, plan, title, rebuild) {
  const value = async (...args) => (await git(root, ...args)).trim()
  await fetchSourceHead(root, current)
  const parents = (await value('show', '-s', '--format=%P', current)).split(' ')
  if (parents.length !== 2 || parents[0] !== plan.source
    || await value('show', '-s', '--format=%B', current) !== title
    || await value('rev-parse', current + '^{tree}') !== await value('rev-parse', expected + '^{tree}')) {
    throw Error('Refresh does not match the generated proposal')
  }
  const previous = parents[1]
  const base = await value('rev-parse', previous + '^1')
  if (base === plan.source) throw Error('Expected an earlier review base')
  await git(root, 'merge-base', '--is-ancestor', base, plan.source)
  const { changes } = JSON.parse(await value('show', previous + ':.rolling-release/review.json'))
  if (!Array.isArray(changes) || changes.length > 1000
    || !changes.every(item => Number.isSafeInteger(item.number) && item.number > 0)) throw Error('Invalid review history')
  const prior = await rebuild(base, changes.map(item => item.number))
  if (prior.kind !== 'release' || prior.baseline !== plan.baseline) throw Error('Release boundary changed')
  const priorTitle = 'chore(release): prepare v' + prior.review.version
  const regenerated = await buildHead(root, prior, priorTitle)
  if (await value('show', '-s', '--format=%B', previous) !== priorTitle
    || await value('rev-parse', previous + '^{tree}') !== await value('rev-parse', regenerated + '^{tree}')) {
    throw Error('Earlier proposal differs from its verified release plan')
  }
}

export async function propose(root, plan, read, rebuild) {
  const { source, review } = plan
  const url = checkJob(process.env, source)
  const project = await native(url, '')
  if (project.id !== identity || project.visibility !== 'public' || project.defaultBranch !== 'main') throw Error('Wrong draft target')
  await requireSourceMainRule({ read: path => native(url, path) })
  if (plan.kind !== 'release') return { kind: plan.kind, writes: false }
  if (review.provider !== 'source' || review.source !== source || review.repository !== repository
    || review.producer !== 'ad5099e0f71f23de9371bf17f9ff12fc6487536a' || !/^\d+\.\d+\.\d+$/.test(review.version)) throw Error('Invalid release record')
  const origin = await sourceCheckoutOrigin(root, repository)
  async function current() {
    if (await sourceCheckoutOrigin(root, repository) !== origin) throw Error('Checkout changed')
    const refs = await sourceRefs(root, { repository }, true, origin)
    if (refs.get('refs/heads/main') !== source) throw Error('Protected main moved')
    await requirePublishedSourceBoundary(root, source, refs, { release: async tag => sourceRelease(await read('/releases/tags/' + tag), tag) })
    return refs.get(ref)
  }
  const title = 'chore(release): prepare v' + review.version
  const before = await current()
  const existing = await openDraft(read)
  let head = await buildHead(root, plan, title)
  await verifyGeneratedTree(root, source, head, plan.files)
  const migrating = before === previous && plan.baseline === landing
  if (existing && before && before !== head) {
    checkDraft(existing, plan, before, title)
    await verifyRefresh(root, before, head, plan, title, rebuild)
    head = before
  }
  if (before && !migrating && before !== head) throw Error('Release branch differs from the verified plan')
  let number
  if (existing) {
    if (before !== head) throw Error('Missing matching branch')
    number = checkDraft(existing, plan, head, title)
  } else {
    if (await current() !== before) throw Error('Source refs changed')
    if (migrating) await advance(root, head, read)
    else if (!before) await pushNewSourceProposal(root, head)
    if (await current() !== head || await openDraft(read)) throw Error('Release branch changed during draft creation')
    const saved = await native(url, '/pulls', { title, body: review.markdown, base: 'main', head: 'release/next', draft: true })
    number = saved.number
    if (!Number.isSafeInteger(number) || number < 1) throw Error('Missing Source pull request number')
  }
  const confirmed = await read('/pulls/' + number)
  if (checkDraft(confirmed, plan, head, title) !== number || await current() !== head) throw Error('Draft readback failed')
  return { number, draft: true, head, version: review.version, created: !existing }
}

// The imported branch still contains the exact head of merged PR #264.
// Preserve that reviewed history as the second parent of a fast-forward.
const previous = 'af9ce7dbf151d129c0c7a1d72407aba1a0bda3ed'
const landing = '45716fe99f65855855c4c4562049062d1b7be476'
async function retainPrevious(root, head, source, title) {
  const value = async (...args) => (await git(root, ...args)).trim()
  await fetchSourceHead(root, previous)
  if (await value('rev-parse', 'v0.12.0^{commit}') !== landing
    || await value('rev-parse', previous + '^{tree}') !== await value('rev-parse', landing + '^{tree}')) throw Error('Unexpected previous release')
  await git(root, 'merge-base', '--is-ancestor', landing, source)
  const tree = await value('rev-parse', head + '^{tree}')
  const stamp = await value('show', '-s', '--format=%ct', source) + ' +0000'
  const name = 'Rolling Release CI'
  const email = 'rolling-release@users.noreply.invalid'
  return execFileSync('git', ['--no-replace-objects', '-C', root, '-c', 'commit.gpgsign=false',
    'commit-tree', tree, '-p', source, '-p', previous, '-m', title], {
    encoding: 'utf8', env: { ...gitEnvironment(), GIT_AUTHOR_NAME: name, GIT_COMMITTER_NAME: name,
      GIT_AUTHOR_EMAIL: email, GIT_COMMITTER_EMAIL: email, GIT_AUTHOR_DATE: stamp, GIT_COMMITTER_DATE: stamp },
  }).trim()
}

async function advance(root, head, read) {
  const old = await read('/pulls/264')
  if (old.state !== 'merged' || old.base !== 'main' || old.head !== 'release/next' || old.headRepo !== repository
    || old.headSha !== previous || old.mergeCommitSha !== landing) throw Error('Previous release provenance mismatch')
  const dir = await mkdtemp(join(tmpdir(), 'release-advance-'))
  try {
    const guard = ['#!/bin/sh', 'read -r local_id new branch old || exit 1',
      'test "$branch" = ' + ref + ' && test "$old" = ' + previous + ' && test "$new" = ' + head + ' || exit 1',
      'if read -r extra; then exit 1; fi', 'exit 0', ''].join('\n')
    await writeFile(join(dir, 'pre-push'), guard, { mode: 0o700 })
    await git(root, '-c', 'core.hooksPath=' + dir, '-c', 'http.followRedirects=false',
      'push', '--no-follow-tags', '--recurse-submodules=no', 'origin', head + ':' + ref)
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
