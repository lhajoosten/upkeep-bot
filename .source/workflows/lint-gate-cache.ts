import { cache, defineWorkflow, manual, push } from '@tanstack-source/ci'

// A hidden job on a bot PR has no network and cannot use a custom image.
// Its independent digest check is mandatory even for a protected cache.
const digest = '83256910c11939a1504c7fefc3f7a48ca2de29f6444a7593d261cfa6191d067b'
const file = '~/.source-tools/lint-gate'
const scanner = () => cache({ key: 'lint-gate-' + digest, paths: [file] })
const verify = 'echo "' + digest + '  $HOME/.source-tools/lint-gate" | sha256sum -c - && ' + file + ' source-scan --help'

export default defineWorkflow('lint-gate-cache', {
  on: [manual({}), push({ branches: ['main'], paths: ['.source/workflows/lint-gate-cache.ts'] })],
}).job('prepare', {
  image: 'lhajoosten/lint-gate@sha256:7401b01c20e26feaee9c28d94638a362abd210e269c9021ab58e25496a4721b5',
  size: 'small',
  user: 'nonroot',
  dependencyCache: false,
  taskCache: false,
  timeoutMinutes: 3,
  steps: [
    scanner(),
    {
      name: 'Stage the reviewed v0.11.0 scanner',
      run: 'install -D -m 755 /usr/local/bin/lint-gate ' + file + ' && ' + verify,
    },
  ],
}).job('verify', {
  needs: ['prepare'],
  user: 'nonroot',
  size: 'small',
  dependencyCache: false,
  taskCache: false,
  timeoutMinutes: 2,
  steps: [
    scanner(),
    { name: 'Verify the offline scanner in the built-in Node image', run: verify },
  ],
})
