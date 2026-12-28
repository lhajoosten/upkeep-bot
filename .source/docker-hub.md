# Publish to Docker Hub

After merging the release proposal, wait for the protected Source build. From a current checkout on Linux amd64 with Node 26, Git, GNU tar and Docker signed in as the publisher, run

```sh
node .source/publish-image.mjs --publish
```

Append `--all` to process Rolling Release, Lint Gate and Upkeep in order. Use `--check` instead of `--publish` to exercise the same checks without pushing. The command can pull or load local images. No token, SHA or version goes on the command line.

The publisher checks the latest release record on Source main, its merged proposal, notes, tree and tag. It skips an existing [Docker Hub version](https://hub.docker.com/r/lhajoosten/upkeep-bot/tags) after checking its pinned digest and labels. For a missing version it requires the matching protected run and the SHA-256 of its untagged archive. It runs the CLI offline, rechecks Source and Docker Hub, pushes only the version, then pulls by digest. Keep a single writer. Save the printed registry digest, which differs from the archive checksum.

## Recovery

Source keeps the archive for three days. If the run failed, the archive expired or a push was interrupted, first inspect both the release and Docker Hub. Never replace a tag or move `latest`. To regenerate a missing export, set `LANDING` to the full merge SHA of the latest reviewed release. This also resumes an interrupted Source publication.

```sh
src ci start rolling-release-publish --ref main -f retryLanding="$LANDING"
```

If Docker Hub already has the version, verify it against the original push receipt with `node .source/publish-image.mjs --verify upkeep-bot "$TAG" "$LANDING" "$DIGEST"`. The explicit `--plan`, `--build` and `--push` modes take a project, tag and landing for manual recovery from a verified checkout. The last two rebuild locally.

## Build metadata

Run `src ci start docker-hub-metadata --ref main` to prepare a three-day Bake artifact from protected main. The job has no registry login, network access or write permissions. Verify the artifact against the same revision before use. From a clean checkout, reproduce the definition and inspect the resolved tags with Docker Buildx.

```sh
sh .source/docker-hub.sh > docker-hub.json
docker buildx bake -f docker-hub.json --print
```

`docker buildx bake -f docker-hub.json --load` builds locally for Linux amd64. Inspect the revision and description labels and test the resulting images before distributing them. Only publish a version tag for a verified release of the same commit. This job never moves `latest` or creates release tags.
