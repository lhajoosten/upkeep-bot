# Docker Hub build metadata

Run `src ci start docker-hub-metadata --ref main` to prepare a three-day Bake artifact from protected main. The job has no registry login, network access or write permissions. Verify the artifact against the same revision before use. From a clean checkout, reproduce the definition and inspect the resolved tags with Docker Buildx.

```sh
sh .source/docker-hub.sh > docker-hub.json
docker buildx bake -f docker-hub.json --print
```

`docker buildx bake -f docker-hub.json --load` builds locally for Linux amd64. Inspect the revision and description labels and test the resulting images before distributing them. Only publish a version tag for a verified release of the same commit. This job never moves `latest` or creates release tags.


## Publish after a Source release merge

The protected `rolling-release-publish` workflow passes the landing SHA to its `docker-hub` job only after successful native publication. A normal main update without a new review record provides no SHA. A failed publication blocks the dependent job. No release PR job can publish. The image job has no Source write grant. It runs in the production environment on protected main with its own Linux amd64 Docker daemon.

Test a published release without creating a proposal, tag, release or registry entry. Use its exact merge SHA. The image version must still be absent.

```sh
src ci start rolling-release-publish --ref main --input imageCheck="$LANDING"
```

The job downloads checksum-pinned Docker packages, uses the [Source Docker settings](https://source.tanstack.com/docs/ci/secrets-cloudflare#build-images-with-docker), mounts the job CA only in BuildKit steps, builds from the released archive, checks the labels and runs the CLI without networking. It uses no application key. This is a build test and gives no evidence of registry write access.

Before enabling a real push, verify that the runner allows authenticated Docker Hub pushes. The documented anonymous pull path alone does not establish this. Use only a separately approved [production secret](https://source.tanstack.com/docs/ci/secrets-use) named `DOCKER_HUB_TOKEN` for Docker Hub user `lhajoosten`, with the minimum available read/write scope and no delete access. Bind it to the Authorization header of `auth.docker.io` and `registry-1.docker.io` only. Never transfer an existing login, store the value in Git or supply it as a workflow input. The job accepts only a native Source placeholder. The optional declaration lets build tests run without a writer. Publication fails closed when the placeholder is unavailable or authentication is rejected.

For interrupted delivery inspect Source and Docker Hub first. If the reviewed release is the latest landing and its image is still absent, resume with `src ci start rolling-release-publish --ref main --input retryLanding="$LANDING"`. The job rechecks the native release, refuses existing image tags, pushes one stable version and verifies the returned digest and image ID. Keep one writer per version. If a tag exists, compare its digest with the original receipt before any further action. Neither this workflow nor a retry updates `latest`.
