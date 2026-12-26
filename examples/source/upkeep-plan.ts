import { defineWorkflow, manual, schedule } from '@tanstack-source/ci'

// Replace with an approved Linux amd64 shell image containing upkeep.
const image = 'registry.example.invalid/ci/upkeep@sha256:0000000000000000000000000000000000000000000000000000000000000000'

export default defineWorkflow('upkeep-plan', {
  on: [manual({}), schedule('0 7 * * 1')],
}).job('monitor', {
  image,
  user: 'nonroot',
  egress: ['pypi.org', 'registry.npmjs.org'],
  steps: [{
    name: 'Plan public dependency updates',
    run: 'test "$TANSTACK_SOURCE_REF" = refs/heads/main && upkeep monitor --target "$TANSTACK_SOURCE_REPOSITORY"',
  }],
})
