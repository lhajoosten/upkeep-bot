# Bind advisory verification to a single scanner image

A registry-backed plan identifies releases reported as fixed. Maintainers also need evidence that the selected advisories disappeared after dependency resolution.

Preparation verifies advisory plans against the staged original and resolved projects using the same operator-supplied immutable Linux image. The image contains both Trivy and its vulnerability database. Verification runs offline and precedes patch publication. It reuses the resource limits and unprivileged Docker execution used for dependency resolution.

The image ID and scan report hashes travel with the prepared patch. Updating the database requires preparing a new image and run. A failed baseline confirmation or persistent finding leaves the checkout intact and produces no patch.
