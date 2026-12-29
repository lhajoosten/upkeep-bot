# Upkeep workflow examples

- [TanStack Source inventory](../../examples/source/upkeep-scan.ts) and
  [plan](../../examples/source/upkeep-plan.ts) cover protected, read-only work.
  See [Source delivery](../source-delivery.md) for the gated draft path.
- [GitHub Actions scheduling and publishing](../github-scheduling.md) explains
  the provider examples in [github/](github), their App permissions and their
  protected configuration. Treat these as operator examples and review the
  repository identity guards before adapting them.
- [Azure Pipelines](../../examples/azure-pipelines) contains the monitor,
  preparation and fixed-run delivery templates. The [Azure delivery guide](../azure-delivery.md)
  describes identity, scope, preview defaults and explicit draft publication.

Use existing stable example paths when pinning external pipeline templates.
