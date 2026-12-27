#!/bin/sh
# Print a Docker Buildx Bake definition for exactly this checkout.
set -eu
rev=$(git rev-parse --verify HEAD)
case "$rev" in ''|*[!0-9a-f]*) exit 1 ;; esac
test "${#rev}" = 40
test "$#" -eq 0
test -z "$(git status --porcelain --untracked-files=no)"
cat <<RECIPE
{
  "group": {
    "default": {
      "targets": [
        "cli"
      ]
    }
  },
  "target": {
    "cli": {
      "context": ".",
      "dockerfile": "Dockerfile",
      "platforms": [
        "linux/amd64"
      ],
      "tags": [
        "docker.io/lhajoosten/upkeep-bot:sha-$rev"
      ],
      "labels": {
        "org.opencontainers.image.title": "Upkeep Bot",
        "org.opencontainers.image.description": "Inventory dependencies, check lockfiles and prepare verified dependency updates.",
        "org.opencontainers.image.source": "https://source.tanstack.com/@lhajoosten/upkeep-bot",
        "org.opencontainers.image.revision": "$rev",
        "org.opencontainers.image.version": "sha-$rev"
      },
      "args": {
        "UPKEEP_VERSION": "sha-$rev",
        "SOURCE_REVISION": "$rev"
      }
    }
  }
}
RECIPE
