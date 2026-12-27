import { defineWorkflow, manual, setup } from '@tanstack-source/ci'

const producer = 'ad5099e0f71f23de9371bf17f9ff12fc6487536a'
export default defineWorkflow('rolling-release-draft', {
  on: [manual({})],
}).job('proposal', {
  concurrency: { group: 'rolling-release-draft', cancelInProgress: false },
  permissions: { push: ['release/next'], pulls: 'create' },
  size: 'small',
  timeoutMinutes: 5,
  checkout: { depth: 0, extra: [{ repo: 'lhajoosten/rolling-release', ref: producer, path: 'release-provider' }] },
  egress: ['source.tanstack.com', 'registry.npmjs.org', 'nodejs.org'],
  dependencyCache: false,
  taskCache: false,
  steps: [
    setup.node({ version: '26.15.1' }),
    {
      name: 'Check protected main and the pinned release planner',
      do: async (ctx) => {
        if (ctx.trust !== 'protected' || ctx.ref !== 'refs/heads/main'
          || ctx.event !== 'manual' || ctx.env.TSS_REPO !== 'lhajoosten/upkeep-bot') {
          throw new Error('Expected protected main')
        }
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head} && test "$(git -C release-provider rev-parse HEAD)" = ${producer}`
      },
    },
    {
      name: 'Install only the frozen planner dependencies',
      workingDirectory: 'release-provider',
      run: 'test "$(pnpm --version)" = 12.31.0 && pnpm install --prod --frozen-lockfile --ignore-scripts',
    },
    {
      name: 'Recompute the release and verify or create one draft',
      do: async (ctx) => {
        const forge = ctx.env.TSS_FORGE_URL
        if (!forge) throw Error('Expected native Source transport')
        await ctx.sh`node --test .source/release-draft.test.mjs`
        await ctx.sh`git fetch --no-tags --no-write-fetch-head origin 'refs/tags/*:refs/tags/*'`
        await ctx.sh`DRAFT_TRUST=${ctx.trust} DRAFT_HEAD=${ctx.head} DRAFT_REF=${ctx.ref} DRAFT_EVENT=${ctx.event} DRAFT_FORGE=${forge} node .source/release-preview.mjs --draft`
      },
    },
  ],
})
