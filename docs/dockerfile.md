# Reviewing runtime image updates

Use `upkeep dockerfile-edit` when you know the exact installed pin and have approved a replacement. The command reads at most 1 MiB of UTF-8 from stdin and writes the edited Dockerfile to stdout. Exit 5 means there was no unambiguous supported edit or an I/O failure. Write to a new file to avoid truncating the input.

```bash
upkeep dockerfile-edit --from "$old_image" --to "$new_image" < Dockerfile > Dockerfile.next
```

Both image references need a tag and lowercase SHA-256 digest in the same repository. Look up both digests in the trusted registry and select the intended platform. Check that the selected stage feeds the deployed image. Updating the builder alone may leave the runtime unchanged.

For an explicit package override, supply the whole assignment. This example uses a Debian OpenSSL override from an isolated test.

```bash
upkeep dockerfile-edit --from 'OPENSSL_VERSION=3.0.17-1~deb12u2' \
  --to 'OPENSSL_VERSION=3.0.22-1~deb12u2' < Dockerfile > Dockerfile.next
```

The editor accepts a unique literal FROM or image ARG used in a FROM, and constrained package pins or version arguments in simple package installation instructions. For an image ARG edit, only one FROM image may contain a variable and it must be a direct reference. Complex shell expressions, multiline package instructions and heredocs are unsupported. It does not choose versions, establish that a pin is newer, check registry provenance, execute build steps, regenerate artifacts, scan images or publish PRs.

## Release checks

1. Identify whether the affected library comes from the base image, an explicit installation or a copied artifact. Check vendor security fixes against the distribution, architecture and installed build. An upstream version alone can miss distribution backports.
2. Build only an approved Dockerfile in an isolated disposable runner. Keep secrets and the host Docker socket away from untrusted builds. Verify downloaded package hashes before installation.
3. Scan the before and after **final images** with the same scanner and database snapshot. Compare package, location and advisory identity. Record remaining and new findings, including the base OS. A scanner match alone cannot prove application reachability.
4. For nginx, check `nginx -t`, an HTTP response and graceful shutdown as the runtime user. Run application tests with the same overrides as deployment. An external build argument can supersede an ARG default.
5. Review the diff, evidence, platform and immutable image digest before promotion. Retain the previous digest for rollback.
