import assert from 'node:assert/strict'
import { test } from 'node:test'
import { checkJob, checkDraft } from './release-draft.mjs'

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
