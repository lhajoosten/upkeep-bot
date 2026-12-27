import { artifact, defineWorkflow, manual } from '@tanstack-source/ci'

// Build the exact protected revision being inventoried. A second checkout of
// this repository by raw SHA is not allowed in a protected Source job.
export default defineWorkflow('upkeep-inventory', {
  on: [manual({})],
}).job('inventory', {
  size: 'small',
  timeoutMinutes: 10,
  egress: ['static.rust-lang.org', 'index.crates.io', 'static.crates.io'],
  dependencyCache: false,
  taskCache: false,
  steps: [
    {
      name: 'Check the protected Source revision',
      do: async (ctx) => {
        if (ctx.trust !== 'protected' || ctx.ref !== 'refs/heads/main'
          || ctx.event !== 'manual' || ctx.env.TSS_REPO !== 'lhajoosten/upkeep-bot') {
          throw new Error('Expected protected main')
        }
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`
      },
    },
    {
      name: 'Build the protected revision and inspect committed dependency files offline',
      run: [
        'set -euo pipefail',
        'work=$(mktemp -d)',
        'mkdir "$work/provider" "$work/project"',
        'git archive HEAD | tar -xf - -C "$work/provider"',
        'git clone --quiet --no-checkout --no-hardlinks . "$work/project"',
        'git -C "$work/project" checkout --quiet --detach "$(git rev-parse HEAD)"',
        'test ! -e upkeep-report && test ! -L upkeep-report',
        'mkdir upkeep-report',
        'git rev-parse HEAD > upkeep-report/base.sha',
        'git rev-parse HEAD > upkeep-report/producer.sha',
        'cd "$work/provider"',
        'curl -fsS https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init -o "$work/rustup-init"',
        'echo "20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c  $work/rustup-init" | sha256sum -c -',
        'chmod 700 "$work/rustup-init"',
        '"$work/rustup-init" --profile minimal --default-toolchain 1.100.0 --no-modify-path -y',
        'CARGO_TARGET_DIR="$work/target" "$HOME/.cargo/bin/cargo" +1.100.0 build --locked -p upkeep-cli',
        'cd - >/dev/null',
        'cd upkeep-report',
        'scan() { env -i PATH=/usr/bin:/bin HOME=/nonexistent "$work/target/debug/upkeep" "$@"; }',
        'scan cargo-inventory --path "$work/project" > cargo.json',
        'sha256sum *.sha *.json > SHA256SUMS',
      ].join('\n'),
    },
    artifact({ name: 'upkeep-inventory', paths: ['upkeep-report/**'], retentionDays: 3 }),
  ],
})
