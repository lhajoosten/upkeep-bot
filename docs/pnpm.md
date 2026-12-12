# pnpm workspaces

Run `upkeep pnpm-inventory --path .` at a workspace root with a checked-in `pnpm-workspace.yaml` and `pnpm-lock.yaml`. The command reads the root and selected nested packages, matches importers to their declarations and reports the written requirement, effective constraint, locked version and catalog or local owner. It accepts a v9 lock and the paired YAML documents produced by pnpm 12. It does not execute pnpm or project scripts.

The [fixture](../tests/fixtures/pnpm) shows a default catalog shared by two runtime consumers, a named catalog in a nested package and local `workspace:*` links. Use the consumer manifest to select a registry pin. The default section is `dependencies`. Use `--group devDependencies` or `--group optionalDependencies` for another section.

```bash
upkeep pnpm-edit --manifest apps/web/package.json --package semver \
  --from 7.7.1 --to 7.7.2 > workspace.next.yaml
upkeep pnpm-edit --manifest packages/nested/format/package.json --package picocolors \
  --from 1.1.0 --to 1.1.1 > named.next.yaml
upkeep pnpm-edit --manifest apps/web/package.json --package ms \
  --from 2.1.2 --to 2.1.3 > web.next.json
```

These are independent previews. A catalog edit emits the updated workspace YAML and preserves every consumer reference. A direct edit emits only the updated package manifest. Never redirect stdout to the source file. Each operation requires an exact current pin and a newer exact registry version. Local links stay local. Inventory failures return 4. A rejected edit returns 5 without emitting partial output.

After reviewing an edit, put the emitted file in its original location in an isolated copy. Regenerate the lock there with an approved pnpm binary and a prefilled store. Verify every importer with a frozen install and run the workspace tests in a trusted fixture.

```bash
pnpm install --offline --lockfile-only --no-frozen-lockfile --ignore-scripts
pnpm install --offline --frozen-lockfile --ignore-scripts
upkeep pnpm-inventory --path .
```

Use a disposable, network-isolated runner without provider credentials. Treat hooks, plugins and config as untrusted. Disabling lifecycle scripts alone does not isolate a project. Review lockfile changes across all affected packages. These explicit commands are separate from automatic npm planning and publication.
