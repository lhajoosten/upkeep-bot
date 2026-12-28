import { artifact, defineWorkflow, manual, push, setup } from '@tanstack-source/ci'

const producer = 'ad5099e0f71f23de9371bf17f9ff12fc6487536a'
export default defineWorkflow('rolling-release-publish', {
  on: [
    push({ branches: ['main'], skipCiPushes: true }),
    manual({ inputs: {
      imageCheck: { type: 'string', description: 'Build and test an already published landing without pushing', default: '' },
      retryLanding: { type: 'string', description: 'Full SHA of the latest reviewed release landing', default: '' } } }),
  ],
  cancelOlderRuns: false,
}).job('publish', {
  outputs: ['landing'],
  concurrency: { group: 'rolling-release-publish', cancelInProgress: false },
  permissions: { push: ['tags'] },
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
          || (ctx.event !== 'manual' && ctx.event !== 'push') || ctx.env.TSS_REPO !== 'lhajoosten/upkeep-bot') {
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
      name: 'Publish the verified Source tag and release notes',
      do: async (ctx) => {
        const retry = ctx.event === 'manual' ? ctx.inputs.retryLanding : ''
        if (ctx.event === 'manual' && ctx.inputs.imageCheck) {
          if (retry || !/^[0-9a-f]{40}$/.test(ctx.inputs.imageCheck)) throw Error('Specify a single published landing')
          ctx.setOutput('landing', ctx.inputs.imageCheck)
          return
        }
        const before = ctx.before ?? ''
        if (ctx.event === 'push') {
          if (!/^[0-9a-f]{40}$/.test(before)) throw new Error('Missing push base')
          const diff = await ctx.sh.nothrow`git diff --quiet ${before} ${ctx.head} -- .rolling-release/review.json`
          if (diff.code === 0) return
          if (diff.code !== 1) throw new Error('Cannot compare release record')
        } else if (!/^[0-9a-f]{40}$/.test(retry)) throw new Error('Expected a full landing SHA')
        const forge = ctx.env.TSS_FORGE_URL
        if (!forge) throw new Error('Expected native Source transport')
        await ctx.sh`node --test .source/release-publish.test.mjs`
        await ctx.sh`git fetch --no-tags --no-write-fetch-head origin 'refs/tags/*:refs/tags/*'`
        await ctx.sh`DRAFT_TRUST=${ctx.trust} DRAFT_HEAD=${ctx.head} DRAFT_REF=${ctx.ref} DRAFT_EVENT=${ctx.event} DRAFT_FORGE=${forge} PUSH_BASE=${before} RETRY_LANDING=${retry} node .source/release-preview.mjs --publish`
        ctx.setOutput('landing', retry || ctx.head)
      },
    },
  ],
}).job('docker-hub', {
  needs: ['publish'],
  if: ctx => Boolean(ctx.needs.publish?.outputs?.landing),
  environment: 'production',
  outputs: ['archiveSha256'],
  docker: true,
  size: 'small',
  timeoutMinutes: 45,
  concurrency: { group: 'docker-hub-release', cancelInProgress: false },
  checkout: { depth: 0 },
  dependencyCache: false,
  taskCache: false,
  egress: ['source.tanstack.com', 'nodejs.org', 'download.docker.com', 'mirror.gcr.io', 'hub.docker.com', 'auth.docker.io', 'registry-1.docker.io', 'production.cloudflare.docker.com', 'production.cloudfront.docker.com', 'docker-images-prod.6aa30f8b08e16409b46e0173d6de2f56.r2.cloudflarestorage.com', 'deb.debian.org', 'index.crates.io', 'static.crates.io', 'static.rust-lang.org'],
  steps: [
    setup.node({ version: '26.15.1' }),
    {
      name: 'Verify the reviewed release, build and test its Linux image',
      do: async (ctx) => {
        const landing = ctx.needs.publish.outputs.landing
        if (ctx.trust !== 'protected' || ctx.ref !== 'refs/heads/main'
          || ctx.env.TSS_REPO !== 'lhajoosten/upkeep-bot' || !/^[0-9a-f]{40}$/.test(landing)) {
          throw Error('Expected the protected release job')
        }
        const check = ctx.event === 'manual' && ctx.inputs.imageCheck
        const expected = ctx.event === 'push' ? ctx.head : ctx.event === 'manual' ? check || ctx.inputs.retryLanding : ''
        if (landing !== expected) throw Error('Unexpected image landing')
        const mode = check ? '--build' : '--export'
        await ctx.sh`node --test .source/publish-image.test.mjs`
        await ctx.sh`bash .source/source-docker.sh upkeep-bot ${landing} ${mode}`
        if (!check) {
          const result = await ctx.sh.nothrow`sha256sum release-image.tar`
          const hash = result.stdout.split(' ')[0]
          if (result.code !== 0 || !/^[0-9a-f]{64}$/.test(hash)) throw Error('Missing image checksum')
          await artifact({ name: 'release-image', paths: ['release-image.tar'], retentionDays: 3 }).do(ctx)
          ctx.setOutput('archiveSha256', hash)
        }
      },
    },
  ],
})
