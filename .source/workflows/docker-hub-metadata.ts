import { artifact, defineWorkflow, manual } from '@tanstack-source/ci'

// The plan contains only image names, build inputs and public OCI labels.
export default defineWorkflow('docker-hub-metadata', {
  on: [manual({})],
}).job('metadata', {
  size: 'small',
  timeoutMinutes: 3,
  egress: [],
  taskCache: false,
  dependencyCache: false,
  steps: [
    {
      name: 'Prepare immutable Docker Hub tags and OCI descriptions',
      do: async (ctx) => {
        if (ctx.trust !== 'protected' || ctx.ref !== 'refs/heads/main'
          || ctx.event !== 'manual' || ctx.env.TSS_REPO !== 'lhajoosten/upkeep-bot') {
          throw new Error('Expected protected main')
        }
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head} && test ! -e docker-hub.json && test ! -L docker-hub.json && sh .source/docker-hub.sh > docker-hub.json`
      },
    },
    artifact({ name: 'docker-hub-metadata', paths: ['docker-hub.json'], retentionDays: 3 }),
  ],
})
