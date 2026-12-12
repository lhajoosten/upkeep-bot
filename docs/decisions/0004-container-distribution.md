# ADR 0004 — Distribute the CLI through GHCR

Status accepted.

Use the release-log stable tag as the source for Upkeep's Linux/amd64 image. Build the locked workspace CLI as a static musl executable in a pinned Rust builder and run it as a non-root user in a `scratch` image. The CLI's offline scan needs the binary and mounted manifests. The initial Debian-based candidate brought in operating-system packages with blocking vulnerabilities. Test the published image contents with mounted fixture repositories before publication.

Publish canonical stable versions to `ghcr.io/lhajoosten/upkeep-bot`. Retain matching published versions on retry and advance `latest` by copying the highest successful version's manifest. Record the digest for automation that needs a fixed image. GitHub Actions serializes registry writes, and the workflow owns the stable and `latest` tags. See the [release runbook](../releasing.md#container-images).

When protected main and the stable Git tag identify the same source, the first channel to publish supplies the immutable image for both. The signing ref differs between those events. Preserve the original build and inventory signatures and require a separate signed acceptance from the second channel after its own policy checks. This avoids duplicate builds while preserving the distinction between building and promoting an artifact. See [verification and recovery](../container-evidence.md).
