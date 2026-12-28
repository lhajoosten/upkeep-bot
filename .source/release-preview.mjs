import { execFileSync } from 'node:child_process'
import { boundary } from '../release-provider/src/controller/cycle.ts'
import { readReleaseConfig } from '../release-provider/src/controller/config.ts'
import { selfPullNumbers } from '../release-provider/src/source/self-consumer.ts'
import { sourceChanges, planSource } from '../release-provider/src/source/preview.ts'
import { mergedPull } from '../release-provider/src/source/remote.ts'

export async function inspect(root, repository, read, draft = false) {
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim()
  const source = git('rev-parse', 'HEAD')
  const producer = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: new URL('../release-provider/', import.meta.url), encoding: 'utf8' }).trim()
  const rebuild = (base, numbers) => compute(root, repository, read, producer, base, numbers)
  const plan = await rebuild(source, await selfPullNumbers(root, ''))
  if (draft) {
    const { propose } = await import('./release-draft.mjs')
    return propose(root, plan, read, rebuild)
  }
  return { kind: plan.kind, source, baseline: plan.baseline, previousVersion: plan.previousVersion, version: plan.review?.version,
    pulls: plan.changes.map(item => item.number), writes: plan.writes }
}

// Source verifies the complete landing range even for a historical review.
async function compute(root, repository, read, producer, source, numbers) {
  const config = await readReleaseConfig(root, source)
  const { baseline, previousVersion } = await boundary(root, source, config.startSha)
  const pulls = []
  for (const n of numbers) {
    const pull = mergedPull(await read('/pulls/' + n), n)
    if (pull.headRepository !== repository) throw Error('Review cross-repository landing')
    pulls.push({ ...pull, repository, state: 'merged', base: 'main' })
  }
  async function tree(head) {
    if (!/^[0-9a-f]{40}$/.test(head)) throw Error('Invalid original head')
    const commit = await read('/commits/' + head)
    if (commit.sha !== head || !/^[0-9a-f]{40}$/.test(commit.tree)) throw Error('Cannot verify original tree')
    return commit.tree
  }
  const changes = await sourceChanges({ root, repository, baseline, source, rows: pulls, readSquashedHeadTree: tree })
  const plan = await planSource({ root, repository, producer, source, baseline, previousVersion, changes, config, provider: 'source' })
  return { ...plan, previousVersion }
}

// The public API supplies evidence for this public repository. Keep the
// native job credential confined to the Source runner's own transport.
const repository = 'lhajoosten/upkeep-bot'
if (process.env.TSS_REPO !== repository) throw Error('Unexpected Source repository')
const endpoint = 'https://source.tanstack.com/api/v1/repos/' + repository
const read = async (path, attempt = 0) => {
  if (path !== '' && path !== '/pulls?state=open&head=release%2Fnext'
    && !/^\/releases\/tags\/v\d+\.\d+\.\d+$/.test(path) && !/^\/(pulls\/[1-9]\d*|commits\/[0-9a-f]{40})$/.test(path)) {
    throw Error('Unsupported request')
  }
  const response = await fetch(endpoint + path, {
    credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(10000),
  })
  if (response.status === 404 && path.startsWith('/pulls/') && attempt < 3) {
    await new Promise(resolve => setTimeout(resolve, 500 * (attempt + 1)))
    return read(path, attempt + 1)
  }
  if (!response.ok) throw Error('Source release evidence unavailable, HTTP ' + response.status)
  return response.json()
}
const project = await read('')
if (project.id !== '03ca10fc-3610-4ac7-8a2c-165105913f5a' || project.visibility !== 'public') {
  throw Error('Expected the public Source repository')
}
if (process.argv[2] === '--publish') {
  const { publish } = await import('./release-publish.mjs')
  console.log(JSON.stringify(await publish(process.cwd(), read, compute)))
} else if (process.argv[2] === '--inspect-landing') {
  const { reconstruct } = await import('./release-publish.mjs')
  const head = execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim()
  const { tag, landing, number } = await reconstruct(process.cwd(), head, process.argv[3], null, read, compute)
  console.log(JSON.stringify({ tag, landing, number, writes: false }))
} else {
  console.log(JSON.stringify(await inspect(process.cwd(), repository, read, process.argv[2] === '--draft')))
}
