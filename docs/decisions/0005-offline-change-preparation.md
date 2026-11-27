# Isolate dependency resolution and publish a local patch

## Decision

Keep discovery read-only. Prepare changes from a saved plan bound to a Git revision and the bytes of each manifest and lockfile. The operator supplies an immutable local Linux resolver image and a dedicated offline cache. Stage only the owning manifest and lockfile for each project and run its package manager with lifecycle scripts or source builds disabled. Verify the resulting inventory before emitting a single patch outside the checkout.

## Consequences

The checkout and its credentials stay outside the resolver. Container execution requires a host CLI with access to a local Docker daemon. Workspace layouts with ambiguous ownership and dependencies absent from the offline cache produce diagnostics. Group members sharing a manifest resolve together. Each project has its own isolated directory, and a failed project prevents publication of the entire patch. A separate platform adapter must apply and reconcile validated patches.
