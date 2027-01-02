import { artifact, defineWorkflow, manual } from '@tanstack-source/ci'

// Extract the pinned amd64 CLI once as described in docs/source-delivery.md.
const digest = '00fb06fdcda51b3ba67c8c5bfe61dc459cd32006f1398a21024f1d9eb100c4ec'
const repository = 'lhajoosten/consumer' // Replace with the authorized full name.

export default defineWorkflow('upkeep-plan', {
  on: [manual({})],
}).job('monitor', {
  user: 'nonroot',
  dependencyCache: false,
  taskCache: false,
  timeoutMinutes: 5,
  egress: ['pypi.org', 'registry.npmjs.org'],
  steps: [
    {
      name: 'Verify the protected main revision',
      do: async (ctx) => {
        if (ctx.trust !== 'protected' || ctx.ref !== 'refs/heads/main'
          || ctx.event !== 'manual' || ctx.env.TSS_REPO !== repository) {
          throw new Error('Expected the approved protected main')
        }
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`
      },
    },
    {
      name: 'Monitor approved public package names',
      run: [
        'set -eu',
        'work=$(mktemp -d)',
        'git rev-parse HEAD',
        'git show HEAD:.source/tools/upkeep > "$work/upkeep"',
        'echo "' + digest + '  $work/upkeep" | sha256sum -c -',
        'chmod 500 "$work/upkeep"',
        'mkdir upkeep-report',
        'git rev-parse HEAD > upkeep-report/base.sha',
        'env -i HOME=/nonexistent PATH=/usr/bin:/bin "$work/upkeep" monitor --target "$TSS_REPO" > upkeep-report/monitor.json',
        'cd upkeep-report && sha256sum base.sha monitor.json > SHA256SUMS',
      ].join('\n'),
    },
    artifact({ name: 'upkeep-monitor', paths: ['upkeep-report/**'], retentionDays: 3 }),
  ],
})
