import assert from 'node:assert/strict'
import { test } from 'node:test'
import { publishLandedSourcePilot } from '../release-provider/src/source/publish.ts'
import { checkJob, repository } from './release-draft.mjs'
import { checkMerge, reconstruct, releaseState } from './release-publish.mjs'

const landing = 'a'.repeat(40)
const tag = 'v1.2.3'
const expected = { landing, tag, notes: 'Reviewed notes\n', number: 12, tree: 'b'.repeat(40) }
const pr = { number: 12, state: 'merged', draft: false, author: 'tanstack-source',
  headRepo: repository, head: 'release/next', base: 'main', headSha: 'c'.repeat(40),
  title: 'chore(release): prepare ' + tag, body: expected.notes, mergeCommitSha: landing }
const release = { tag, name: tag, targetOid: landing, body: expected.notes,
  draft: false, prerelease: false, files: [] }

test('a protected main push can publish but cannot enter the manual proposal job', () => {
  const forge = 'http://runner.invalid/api/v1'
  const env = { TSS_REPO: repository, TSS_FORGE_URL: forge, DRAFT_FORGE: forge, TSS_TOKEN: 'test-only',
    TANSTACK_SOURCE_JOB_ID: 'job', TANSTACK_SOURCE_SHA: landing, DRAFT_HEAD: landing,
    DRAFT_TRUST: 'protected', DRAFT_REF: 'refs/heads/main', DRAFT_EVENT: 'push' }
  assert.equal(checkJob(env, landing, true), forge + '/repos/' + repository)
  assert.throws(() => checkJob(env, landing))
  for (const edit of [{ DRAFT_TRUST: 'trusted' }, { DRAFT_EVENT: 'pull_request' },
    { TSS_REPO: 'other/repository' }, { DRAFT_HEAD: pr.headSha }, { DRAFT_REF: 'refs/heads/topic' }]) {
    assert.throws(() => checkJob({ ...env, ...edit }, landing, true))
  }
})

test('only the merged native proposal with the exact title, body and tree qualifies', () => {
  const commit = { sha: pr.headSha, tree: expected.tree }
  checkMerge(pr, expected, commit)
  for (const edit of [{ number: 0 }, { author: 'human' }, { draft: true }, { state: 'open' },
    { head: 'feature' }, { base: 'release' }, { headRepo: 'fork/project' }, { mergeCommitSha: pr.headSha },
    { title: 'other' }, { body: 'other' }, { headSha: landing }]) {
    assert.throws(() => checkMerge({ ...pr, ...edit }, expected, commit))
  }
  assert.throws(() => checkMerge(pr, expected, { ...commit, tree: landing }))
})

test('rejects invalid recovery inputs before reading evidence', async () => {
  await assert.rejects(reconstruct('.', landing, 'main', null), /latest release/)
})

test('rejects conflicting refs, notes, targets and draft releases', () => {
  const ref = 'refs/tags/' + tag
  const refs = new Map([[ref, landing]])
  assert.throws(() => releaseState(expected, new Map([[ref, pr.headSha]]), null))
  assert.throws(() => releaseState(expected, new Map(), release))
  for (const edit of [{ targetOid: pr.headSha }, { draft: true }, { prerelease: true },
    { body: 'other' }, { name: 'other' }, { tag: 'other' }, { files: [{}] }]) {
    assert.throws(() => releaseState(expected, refs, { ...release, ...edit }))
  }
})

test('a repeated publication only reads the exact tag and release', async () => {
  const refs = new Map()
  const writes = []
  let raw = null
  const publish = () => publishLandedSourcePilot(expected,
    async () => releaseState(expected, refs, raw),
    async (name, sha) => { refs.set('refs/tags/' + name, sha); writes.push(name) },
    async (name, body) => { raw = { ...release, name, body }; writes.push(body) })
  assert.equal((await publish()).reused, false)
  assert.equal((await publish()).reused, true)
  assert.deepEqual(writes, [tag, expected.notes])
})
