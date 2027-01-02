import { defineWorkflow, pullRequest } from '@tanstack-source/ci'

// Extract the pinned amd64 CLI once as described in docs/source-delivery.md.
const digest = '00fb06fdcda51b3ba67c8c5bfe61dc459cd32006f1398a21024f1d9eb100c4ec'

export default defineWorkflow('upkeep-scan', {
  on: [pullRequest({ branches: ['main'] })],
}).job('scan', {
  user: 'nonroot',
  dependencyCache: false,
  taskCache: false,
  timeoutMinutes: 5,
  egress: [],
  steps: [
    {
      name: 'Verify the candidate revision',
      do: async (ctx) => {
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`
      },
    },
    {
      name: 'Scan npm and Python declarations offline',
      run: [
        'set -eu',
        'work=$(mktemp -d)',
        'git rev-parse HEAD',
        'git show HEAD:.source/tools/upkeep > "$work/upkeep"',
        'echo "' + digest + '  $work/upkeep" | sha256sum -c -',
        'chmod 500 "$work/upkeep"',
        'env -i HOME=/nonexistent PATH=/usr/bin:/bin "$work/upkeep" scan --format json',
      ].join('\n'),
    },
  ],
})
