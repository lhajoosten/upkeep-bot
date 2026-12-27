import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { preparePilotCommit } from '../release-provider/src/source/proposal.ts'
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { checkJob, checkDraft, verifyRefresh } from './release-draft.mjs'

const source = '1'.repeat(40)
const head = '2'.repeat(40)
const title = 'chore(release): prepare v1.2.3'
const repo = 'lhajoosten/upkeep-bot'
const forge = 'http://runner.invalid/api/v1'
const plan = { source, review: { markdown: 'Reviewed notes' } }

test('only the protected manual job can create drafts', () => {
  const job = {
    TSS_REPO: repo, TSS_FORGE_URL: forge, DRAFT_FORGE: forge, TSS_TOKEN: 'test-only',
    TANSTACK_SOURCE_SHA: source, TANSTACK_SOURCE_JOB_ID: 'test', DRAFT_HEAD: source,
    DRAFT_TRUST: 'protected', DRAFT_EVENT: 'manual', DRAFT_REF: 'refs/heads/main',
  }
  assert.equal(checkJob(job, source), forge + '/repos/' + repo)
  for (const key of Object.keys(job)) {
    assert.throws(() => checkJob({ ...job, [key]: '' }, source))
  }
  for (const edit of [
    { TSS_REPO: 'other/project' }, { DRAFT_HEAD: head }, { DRAFT_TRUST: 'trusted' },
    { DRAFT_EVENT: 'pull_request' }, { DRAFT_REF: 'refs/heads/release/next' },
    { TSS_FORGE_URL: 'https://other.invalid/api/v1' }, { TSS_TOKEN: 'tsi_test' },
    { ROLLING_RELEASE_SOURCE_APP_SECRET: 'not-allowed' },
    { TSS_FORGE_URL: 'https://source.tanstack.com/api/v1', DRAFT_FORGE: 'https://source.tanstack.com/api/v1' },
  ]) assert.throws(() => checkJob({ ...job, ...edit }, source))
})

test('reuse requires exact bot ownership, draft status, both commits and release notes', () => {
  const draft = { number: 7, headRepo: repo, state: 'open', author: 'tanstack-source',
    head: 'release/next', base: 'main', draft: true, baseSha: source, headSha: head,
    title, body: plan.review.markdown }
  assert.equal(checkDraft(draft, plan, head, title), 7)
  for (const edit of [
    { number: 0 }, { headRepo: 'other/project' }, { author: 'other' }, { draft: false },
    { baseSha: head }, { headSha: source }, { state: 'closed' }, { head: 'feature' },
    { base: 'feature' }, { title: '' }, { body: 'Other notes' }, { autoMerge: {} },
  ]) assert.throws(() => checkDraft({ ...draft, ...edit }, plan, head, title))
})

test('refresh verifies both trees, parent order, title and release boundary', async t => {
  const root = mkdtempSync(join(tmpdir(), 'refresh-test-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim()
  git('init','-q')
  git('config','user.name','Test')
  git('config','user.email','fixture@example.invalid')
  git('commit','-q','--allow-empty','-m','base')
  const base = git('rev-parse','HEAD')
  git('commit','-q','--allow-empty','-m','next')
  const source = git('rev-parse','HEAD')
  const files = new Map([['.rolling-release/review.json',JSON.stringify({ changes: [{number: 7}] })]])
  const prior = {kind: 'release', source: base, files, baseline: base, review: {version:'1.2.3'}}
  const plan = {source, baseline: base}
  const previous = (await preparePilotCommit({root, source: base, files, title})).head
  const expected = (await preparePilotCommit({root, source, files: new Map([['CHANGELOG.md','new']]), title})).head
  const merge = (a,b,tree,subject) => git('commit-tree',tree+'^{tree}','-p',a,'-p',b,'-m',subject)
  const good = merge(source,previous,expected,title)
  const rebuild = (sha, numbers) => {
    assert.equal(sha, base)
    assert.deepEqual(numbers, [7])
    return prior
  }
  const verify = (head, fn = rebuild) => verifyRefresh(root,head,expected,plan,title,fn)
  await verify(good)
  for (const bad of [expected, merge(previous,source,expected,title),
    merge(source,previous,previous,title), merge(source,previous,expected,'wrong')]) {
    await assert.rejects(verify(bad), /does not match/)
  }
  await assert.rejects(verify(good, () => ({ ...prior, baseline: source })), /boundary/)
  const altered = new Map([...files, ['unreviewed', 'file']])
  const bad = (await preparePilotCommit({root,source:base,files:altered,title})).head
  await assert.rejects(verify(merge(source,bad,expected,title)), /Earlier proposal differs/)
})
