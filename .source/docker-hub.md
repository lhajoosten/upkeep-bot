# Docker Hub build metadata

Run `src ci start docker-hub-metadata --ref main` to prepare a three-day Bake artifact from protected main. The job has no registry login, network access or write permissions. Verify the artifact against the same revision before use. From a clean checkout, reproduce the definition and inspect the resolved tags with Docker Buildx.

```sh
sh .source/docker-hub.sh > docker-hub.json
docker buildx bake -f docker-hub.json --print
```

`docker buildx bake -f docker-hub.json --load` builds locally for Linux amd64. Inspect the revision and description labels and test the resulting images before distributing them. Only publish a version tag for a verified release of the same commit. This job never moves `latest` or creates release tags.


## Publish after a Source release merge

The protected `rolling-release-publish` workflow publishes the reviewed Source tag and release, then tests the Linux amd64 image offline. It exports an untagged Docker archive as the three-day `release-image` artifact and records its SHA-256 in the job output `archiveSha256`. The hosted builder has no registry writer. A successful build alone does not mean an image was pushed.

For a build-only check, set `LANDING` to the full release merge SHA and run `src ci start rolling-release-publish --ref main -f imageCheck="$LANDING"`. To recover a missing release, verify the latest reviewed landing first and use `-f retryLanding="$LANDING"` instead. Recovery can publish the Source tag and release.

The temporary publisher uses an authenticated local Docker engine. From a reviewed checkout, set `TAG` to the exact stable version including the v prefix. Run the preflight first. If the destination is missing, the second command rebuilds from that release, tests it, pushes that version only and verifies the registry digest.

```sh
node .source/publish-image.mjs --plan upkeep-bot "$TAG" "$LANDING"
node .source/publish-image.mjs --push upkeep-bot "$TAG" "$LANDING"
```

After an interruption, inspect [Docker Hub](https://hub.docker.com/r/lhajoosten/upkeep-bot/tags) first. If the tag exists, use `--verify upkeep-bot "$TAG" "$LANDING" "$DIGEST"` with the original push digest. Never replace a version or move `latest`. The archive checksum is distinct from the registry digest.
