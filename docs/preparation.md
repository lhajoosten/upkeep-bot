# Local change preparation

Save a complete JSON plan from the root of a Git checkout. Select a proposed entry by its manifest, declaration group, package and target. The initial implementation supports individual npm and Python updates with an adjacent package-lock.json or uv.lock.

```sh
upkeep plan --path . --format json > /tmp/update-plan.json
upkeep prepare --path . --plan /tmp/update-plan.json \
  --manifest package.json --group dependencies --package widget --target 1.0.1 \
  --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" \
  --output /tmp/widget.patch
git apply --check /tmp/widget.patch
```

The operator supplies a trusted, locally installed Linux image by its full sha256 image ID. The image must contain a POSIX shell, cp, and the selected manager. Python resolution also needs a compatible interpreter. Prepare requires Git and access to the local Docker socket. Use a dedicated cache outside the checkout containing the selected packages and their metadata. For npm, use npm's cache layout. For uv, use its cache or configure the pinned image to read a wheel index under /seed. Never place credentials in the image or cache.

The CLI checks the Git revision and the SHA-256 of the plan inputs before staging two files in a new directory. The resolver runs as the staging directory owner with a read-only root filesystem, a read-only cache mount, network disabled, all capabilities dropped, one CPU, 512 MiB memory, 64 processes and a 90-second execution timeout. Its writable mounts are the staged project and a bounded temporary filesystem. npm lifecycle scripts and uv source builds are disabled.

Exact updates change the selected declaration. For npm updates within a range, resolution uses a temporary exact pin, then restores the original range and runs the offline resolver again. Python uses a package-specific upgrade constraint. Prepare checks the final inventory, expected version, declaration group and allowed file set. It writes a new Git patch outside the checkout after verification. Failures discard the working copy. An existing output file is preserved.
