import { defineWorkflow, manual, setup } from '@tanstack-source/ci'

const producer = 'ad5099e0f71f23de9371bf17f9ff12fc6487536a'
export default defineWorkflow('rolling-release-preview', {
  on: [manual({})],
}).job('preview', {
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
      name: 'Verify the complete release range against merged pull requests',
      run: [
        'set -eu',
        'git fetch --no-tags --no-write-fetch-head origin "refs/tags/*:refs/tags/*"',
        'node .source/release-preview.mjs',
      ].join('\n'),
    },
  ],
})
