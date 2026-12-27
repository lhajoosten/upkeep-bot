import { execFileSync } from 'node:child_process'
import { boundary } from '../release-provider/src/controller/cycle.ts'
import { readReleaseConfig } from '../release-provider/src/controller/config.ts'
import { selfPullNumbers } from '../release-provider/src/source/self-consumer.ts'
import { sourceChanges, planSource } from '../release-provider/src/source/preview.ts'
import { mergedPull } from '../release-provider/src/source/remote.ts'

export async function inspect(root, repository, read) {
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim()
  const source = git('rev-parse', 'HEAD')
  const producer = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: new URL('../release-provider/', import.meta.url), encoding: 'utf8' }).trim()
  const config = await readReleaseConfig(root, source)
  const { baseline, previousVersion } = await boundary(root, source, config.startSha)
  const pulls = []
  for (const n of await selfPullNumbers(root, '')) {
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
  const changes = await sourceChanges(root, repository, baseline, source, pulls, tree)
  const plan = await planSource(root, repository, producer, source, baseline, previousVersion, changes, config, 'source')
  return { kind: plan.kind, source, baseline, previousVersion, version: plan.review?.version,
    pulls: changes.map(item => item.number), writes: plan.writes }
}

const { TSS_FORGE_URL: forge, TSS_REPO: repository, TSS_TOKEN: token } = process.env
if (repository !== 'lhajoosten/upkeep-bot' || !token || !/^https?:\/\/[a-z0-9.-]+(:\d+)?\/api\/v1\/?$/i.test(forge)
    || /^http:\/\/source\.tanstack\.com\.?[:/]/i.test(forge)) throw Error('Expected Source job transport')
const read = async path => {
  if (!/^\/(pulls\/[1-9]\d*|commits\/[0-9a-f]{40})$/.test(path)) throw Error('Unsupported request')
  const response = await fetch(forge.replace(/\/$/, '') + '/repos/' + repository + path, {
    headers: { authorization: 'Bearer ' + token }, redirect: 'error', signal: AbortSignal.timeout(10000),
  })
  if (!response.ok) throw Error('Source could not verify the release evidence')
  return response.json()
}
console.log(JSON.stringify(await inspect(process.cwd(), repository, read)))
