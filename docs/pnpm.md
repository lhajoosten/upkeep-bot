# pnpm workspaces

Run `upkeep pnpm-inventory --path .` at a project root with a checked-in `pnpm-lock.yaml` and optionally `pnpm-workspace.yaml`. The command reads the root and selected nested packages, matches importers to their declarations and reports the written requirement, effective constraint, locked version and catalog or local owner. It accepts a v9 lock and the paired YAML documents produced by pnpm 12, including nested peer contexts whose registry package identities match the exact lock snapshot. It does not execute pnpm or project scripts.

The [fixture](../tests/pnpm) shows a default catalog shared by two runtime consumers, a named catalog in a nested package and local `workspace:*` links. Use the consumer manifest to select a registry pin. The default section is `dependencies`. Use `--group devDependencies` or `--group optionalDependencies` for another section.

```bash
upkeep pnpm-edit --manifest apps/web/package.json --package semver \
  --from 7.7.1 --to 7.7.2 > workspace.next.yaml
upkeep pnpm-edit --manifest packages/nested/format/package.json --package picocolors \
  --from 1.1.0 --to 1.1.1 > named.next.yaml
upkeep pnpm-edit --manifest apps/web/package.json --package ms \
  --from 2.1.2 --to 2.1.3 > web.next.json
```

These are independent previews. A catalog edit emits the updated workspace YAML and preserves every consumer reference. A direct edit emits only the updated package manifest. Never redirect stdout to the source file. Pin edits require an exact current pin and a newer exact registry version. For a direct compatible range, pass `--lockfile-only` and the current locked version to select a newer exact version satisfying the unchanged range. Catalog ranges are unsupported. Local links stay local. Inventory failures return 4. A rejected edit returns 5 without emitting partial output.

Consumers can define dependency groups using the existing `updates.groups` configuration in their repository's `upkeep.yaml`. The scheduler selects a common eligible stable release for a configured group whose direct members share a locked version in one importer and dependency section. A selected target must satisfy every range in the group. Existing ranges are preserved, and any exact pins advance together with the shared lock. A group is supplied to native preparation with `--update-group <name>` and repeated `--with-package <name>` arguments alongside the first selected package. The report verifies every member and the shared lockfile. Unsupported group shapes are deferred; undeclared packages remain individual candidates.

## Prepare a verified patch

Use a clean checkout at the reviewed commit, a non-root Linux account with access to local Docker, and an operator-approved image containing a verified stable pnpm tool version (11 or newer), a POSIX shell and GNU diffutils. An explicit root `packageManager` pin must match the resolver exactly. For a root manifest without a pin, supply the verified exact tool version with `--resolver-version`. The recurring scheduler selects the latest stable upstream release by default for such projects. Supply a separate, trusted, credential-free seed containing the store and registry metadata for every required version. No provider credentials are needed during preparation.

From the repository root, capture the inventory and Git revision before review. For a nested workspace or standalone project, pass `--path frontend` to `pnpm-inventory` and `--workspace frontend` to `pnpm-prepare`; selections remain relative to that project, while patches and reports contain repository-relative paths. Protect these files from other writers. Set `IMAGE_ID` to the immutable local image ID and `SEED` to the seed directory.

```bash
bundle=$(mktemp -d)
git rev-parse HEAD > "$bundle/base"
upkeep pnpm-inventory > "$bundle/inventory.json"
# Review the inventory and approve an exact target.
upkeep pnpm-prepare --inventory "$bundle/inventory.json" --base "$(cat "$bundle/base")" \
  --manifest apps/web/package.json --package semver --from 7.7.1 --to 7.7.2 \
  --resolver-image "$IMAGE_ID" --resolver-cache "$SEED" \
  --output "$bundle/update.patch" > "$bundle/prepared.json"
upkeep azure-preview --target /trusted/azure.json --report "$bundle/prepared.json" \
  --patch "$bundle/update.patch"
```

Preparation checks the byte-exact inventory and revision before and after resolution. It stages regular committed files only, up to 512 inputs of at most 1 MiB each and 32 MiB total. It rejects workspace hooks, project registry configuration, alternate toolchain pins, unsupported workspace settings and noncanonical sources anywhere in the lock, including transitive and toolchain packages. `pnpm-inventory --preparation` preflights these restrictions before an online seed. A root `.npmrc` containing exactly one nonnegative integer `minimum-release-age` setting is supported, bound to the input evidence and preserved through native resolution. Other `.npmrc` settings and nested `.npmrc` files remain unsupported. The resolver has no network, receives read-only inputs and seed, and runs offline with scripts and pnpmfile hooks disabled. It regenerates the lockfile then verifies a frozen install in disposable storage. Only the lockfile can be exported from the resolver. Missing packages, unexpected edits or mismatched importer resolutions abort preparation. Refill an incomplete seed in a separate trusted job and retry with a new output path.

Workspaces declaring `permissions` or `skills` require pnpm 12.30.0 or newer. Both the online seed and offline resolver explicitly set `PNPM_CONFIG_SKILLS_DIRS=[]` to disable agent skill linking without editing the consumer workspace settings. Older resolvers remain available for workspaces without these properties. For an unpinned project, `pnpm-inventory --preparation --resolver-version <version>` validates the exact selected tool before it processes workspace inputs.

The report records the base revision, image ID, selected update, every importer digest and the patch digest. Review the complete patch, including transitive lock changes. A direct compatible-range update preserves its manifest byte-for-byte and changes only the lockfile. A shared catalog has one owner regardless of the consumer selected. There is no automatic registry discovery, policy selection or grouping here. Azure rollout controls classify the candidate as npm.

Use [Azure delivery controls](azure-delivery.md) with the same checkout, report and patch. The report contains hashes only, so the runner needs Git and access to the recorded commit. The artifact-only container example requires embedded file contents and cannot consume this report. For an authorized draft, set the target rollout to publish and use `azure-publish` with the same arguments and runner identity. Repeat that command with unchanged evidence to reconcile the same draft. Keep publication credentials out of the resolver job.

## Optional public npm release notes

To include a release link, add both flags to the preparation command above.

```bash
upkeep pnpm-prepare --inventory "$bundle/inventory.json" --base "$(cat "$bundle/base")" \
  --manifest apps/web/package.json --package semver --from 7.7.1 --to 7.7.2 \
  --resolver-image "$IMAGE_ID" --resolver-cache "$SEED" \
  --npm-metadata /trusted/semver.json --github-releases /trusted/releases.json \
  --output "$bundle/linked.patch" > "$bundle/linked.json"
```

Supply the full public npm package response for the selected name, including `versions` and `time`, and the [GitHub evidence snapshot](pr-context.md) from approved repositories. The runner must establish provenance and protect both inputs. Use bounded regular files outside the checkout, without symlinks or parent traversal. Preparation reads the files locally and never requests URLs from the package or snapshot.

The target record must identify the exact name and version and use the canonical public npm tarball URL. Invalid evidence, private routes and mismatched targets stop preparation. A validated package changelog takes precedence over an unambiguous GitHub match. With neither flag, or when no validated link matches, the report leaves `release_notes` empty. For a group, these single-package evidence flags apply only to the package identified by `--package`; other members have no release-notes link. The link affects the report and draft text only. The workspace patch stays the same.

## Reproduce the offline rehearsal

On a trusted, network-enabled seed builder with the approved pnpm 12.29.0 executable on PATH, populate the public packages for the fixture. The store and metadata cache must use the same pnpm version and platform as the resolver.

```bash
SEED=$(mktemp -d)
(
  cd "$SEED" || exit 1
  export HOME="$SEED" XDG_CACHE_HOME="$SEED/cache"
  pnpm store add --store-dir="$SEED/store" --registry=https://registry.npmjs.org/ \
    semver@7.7.1 semver@7.7.2 picocolors@1.1.0 picocolors@1.1.1 ms@2.1.2 ms@2.1.3
)
```

After the seed writer exits, checkpoint its SQLite index before making the store read-only. In the Linux pnpm 12.29.0 rehearsal, all six rows were in the write-ahead log and offline resolution reported a missing tarball until checkpointed. Run this only on the isolated writable seed, never on a live store.

```sh
python3 - "$SEED/store/v11/index.db" <<'PYTHON'
import sqlite3, sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).resolve(strict=True).as_uri()+"?mode=rw", uri=True) as db:
    if db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone() != (0, 0, 0):
        raise SystemExit("Seed still in use")
PYTHON
```

For the fixture, use a local Node 24 Linux image with the approved standalone pnpm executable at `/usr/local/bin/pnpm`. Record the immutable base image digest and verify the npm archive integrity before copying the executable. From the Upkeep source tree, run the following against the approved image.

```bash
cargo build --locked
python3 -B scripts/check-pnpm-preparation.py target/debug/upkeep "$IMAGE_ID" "$SEED"
```

The rehearsal copies the trusted fixture into temporary Git checkouts. It rejects hooks, stale input and an incomplete store. It independently applies each patch, installs offline, exercises runtime imports across two local links and verifies the default, named and direct versions. Only the rehearsal executes JavaScript against the trusted fixture. The loopback Azure service checks report-only behavior, an interrupted create, recovery and an unchanged draft ID and source head on retry. It never contacts Azure.

For a verified pnpm 12.30.0+ image, `python3 -B scripts/check-pnpm-skill-preparation.py target/debug/upkeep "$IMAGE_ID" "$PNPM_VERSION"` rehearses the online seed and offline grouped patch using real public packages. It includes a positive control that links an approved skill, then verifies that preparation produces no agent skill links and preserves the workspace configuration. The rehearsal requires access to the public npm registry.

Read-only inventory also accepts standalone `package.json` and `pnpm-lock.yaml` projects with one root importer and no competing lockfile. Workspace definitions may omit `packages` or use `packages: ['.']` to select only the root. Inventory recognizes `allowBuilds`, `engineStrict`, `saveExact`, `minimumReleaseAgeExclude`, typed `permissions` and `skills.dirs`, with other settings still requiring explicit support. Isolated preparation accepts standalone and explicit workspaces, including typed `permissions` and `skills.dirs` when the selected tool supports the runner-controlled skill-linking override described above. The resolver always uses `--ignore-scripts` and `--ignore-pnpmfile`.

The protected recurring scheduler builds a local resolver image on demand from an approved immutable official Node base and the exact stable immutable release from the upstream `pnpm/pnpm` GitHub repository. It validates the canonical release asset URL, immutable release status, size and independently published SHA-256 digest before building without network access, and verifies the local image identity and tool version. Previously published explicit resolver digests remain supported for exact pilot policies. The cache seed runs pnpm’s online verification of both committed and updated locks, with scripts and pnpmfile hooks disabled. It retains pnpm’s native content-hash and policy-bound `lockfile-verified.jsonl` evidence alongside the versioned registry metadata and store. The offline resolver consumes that evidence using pnpm’s normal verification controls. Runner-local project-registration symlinks are excluded from the private OCI cache.
