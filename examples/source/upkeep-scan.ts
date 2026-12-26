import { defineWorkflow, pullRequest } from '@tanstack-source/ci'

// Replace with an approved Linux amd64 shell image containing upkeep.
const image = 'registry.example.invalid/ci/upkeep@sha256:0000000000000000000000000000000000000000000000000000000000000000'

export default defineWorkflow('upkeep-scan', {
  on: [pullRequest({ branches: ['main'] })],
}).job('scan', {
  image,
  user: 'nonroot',
  egress: [],
  steps: [{ name: 'Scan manifests offline', run: 'upkeep scan --format json' }],
})
