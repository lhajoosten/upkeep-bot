import assert from "node:assert/strict";
import { test } from "node:test";
import {
  checkEvidence,
  hostedRecipe,
  hubDigest,
  publishOnce,
  recipe,
  requireWriter,
  target,
} from "./publish-image.mjs";

const landing = "1".repeat(40);
const t = target("rolling-release", "v1.3.1", landing);
const hash = "sha256:" + "a".repeat(64);
const id = "sha256:" + "b".repeat(64);

test("only fixed repositories, stable versions and full landing IDs are accepted", () => {
  assert.equal(t.ref, "docker.io/lhajoosten/rolling-release:v1.3.1");
  for (const name of ["observabot", "../lint-gate", "someone/rolling-release"])
    assert.throws(() => target(name, t.tag, landing));
  for (const tag of ["latest", "v01.0.0", "v1", "v1.2.3-rc1", "v1.2.3\n"])
    assert.throws(() => target(t.name, tag, landing));
  assert.throws(() => target(t.name, t.tag, "HEAD"));
});

test("the reviewed tree, merge, repository and exact release notes must agree", () => {
  const pr = {
    number: 1,
    state: "merged",
    draft: false,
    author: "tanstack-source",
    headRepo: t.repo,
    base: "main",
    head: "release/next",
    headSha: "2".repeat(40),
    title: "chore(release): prepare " + t.tag,
    body: "## v1.3.1\n\nChanges",
    mergeCommitSha: landing,
  };
  const head = { sha: pr.headSha, tree: "3".repeat(40) };
  const release = {
    targetOid: landing,
    tag: t.tag,
    name: t.tag,
    body: pr.body,
    draft: false,
    prerelease: false,
  };
  const check = (p = {}, h = {}, r = {}) =>
    checkEvidence(t, 1, head.tree, { ...pr, ...p }, { ...head, ...h }, { ...release, ...r });
  check();
  for (const edit of [
    { base: "dev" },
    { state: "open" },
    { body: "" },
    { author: "other" },
    { headRepo: "fork/project" },
    { mergeCommitSha: pr.headSha },
  ])
    assert.throws(() => check(edit));
  assert.throws(() => check({}, { tree: landing }));
  for (const edit of [
    { body: "changed" },
    { targetOid: pr.headSha },
    { draft: true },
    { prerelease: true },
    { name: "other" },
  ])
    assert.throws(() => check({}, {}, edit));
});

test("only an explicit missing tag at the chosen destination permits a push", () => {
  const errinfo = { namespace: "lhajoosten", repository: t.name, tag: t.tag };
  assert.equal(hubDigest(t, { status: 404, data: { errinfo } }), null);
  assert.equal(hubDigest(t, { status: 200, data: { name: t.tag, digest: hash } }), hash);
  for (const status of [403, 404, 429, 503])
    assert.throws(() => hubDigest(t, { status, data: {} }));
  assert.throws(() =>
    hubDigest(t, { status: 404, data: { errinfo: { ...errinfo, tag: "latest" } } }),
  );
  assert.throws(() => hubDigest(t, { status: 200, data: { name: t.tag, digest: "unknown" } }));
});

test("use the released lockfile toolchain and a locked, isolated Lint Gate build", () => {
  const original = "FROM base\nRUN npm install --global pnpm@12.14.0\n";
  assert.equal(
    recipe(t, original, "pnpm@12.31.0"),
    "FROM base\nRUN npm install --global pnpm@12.31.0\n",
  );
  assert.throws(() => recipe(t, original, "pnpm@latest"));
  const lint = target("lint-gate", "v0.11.0", landing);
  const compiled = recipe(lint, "COPY --chmod=755 lint-gate /usr/local/bin/lint-gate");
  assert.match(compiled, /cargo build --locked --release --bin lint-gate/);
  assert.match(compiled, /COPY --from=compiler --chmod=755/);
  assert.throws(() => recipe(lint, "FROM other"));
  assert.equal(recipe(target("upkeep-bot", "v0.13.0", landing), original), original);
});

const forbidDocker = () => assert.fail("Unexpected Docker operation");

test("stop before writing on changed Source evidence or an existing version", async () => {
  await assert.rejects(
    publishOnce(
      t,
      id,
      () => {
        throw Error("Moved");
      },
      () => null,
      forbidDocker,
    ),
    /Moved/,
  );
  await assert.rejects(
    publishOnce(
      t,
      id,
      () => {},
      () => hash,
      forbidDocker,
    ),
    /overwrite/,
  );
});

test("push exactly one version and require independent readback by digest", async () => {
  const calls = [];
  const run = (...args) => {
    calls.push(args);
    return args[1] === "inspect" ? id : "v1.3.1: digest: " + hash + " size: 1301";
  };
  const result = await publishOnce(
    t,
    id,
    () => {},
    () => null,
    run,
    (...args) => args,
  );
  assert.deepEqual(result, [t, hash, id]);
  assert.deepEqual(calls, [
    ["image", "tag", id, t.ref],
    ["image", "inspect", "--format", "{{.Id}}", t.ref],
    ["image", "push", t.ref],
  ]);
  await assert.rejects(
    publishOnce(
      t,
      id,
      () => {},
      () => null,
      () => id,
      () => assert.fail(),
    ),
    /Unknown push outcome/,
  );
  await assert.rejects(
    publishOnce(
      t,
      id,
      () => {},
      () => null,
      run,
      () => {
        throw Error("Conflict");
      },
    ),
    /Conflict/,
  );
});

test("the hosted writer accepts only a native placeholder for this job and project", () => {
  const env = {
    TSS_REPO: t.repo,
    TANSTACK_SOURCE_JOB_ID: "test",
    SOURCE_BUILD_CA: "/job-ca",
    DOCKER_HUB_TOKEN: "tss_ph_" + "x".repeat(40),
  };
  requireWriter(t, env);
  for (const key of Object.keys(env)) assert.throws(() => requireWriter(t, { ...env, [key]: "" }));
  assert.throws(() => requireWriter(t, { ...env, DOCKER_HUB_TOKEN: "raw-credential" }));
  assert.throws(() => requireWriter(t, { ...env, TSS_REPO: "lhajoosten/lint-gate" }));
});
test("hosted builds retain signed HTTPS repositories and use temporary CA mounts", () => {
  const base = "FROM scratch\nRUN apt-get update && apt-get install -y git\nRUN pnpm install\n";
  const transformed = hostedRecipe(base);
  assert.equal(transformed.match(/--mount=type=secret,id=source_ca,required=true/g).length, 2);
  assert.equal(transformed.match(/Acquire::https::CaInfo=/g).length, 2);
  assert.match(transformed, /npm_config_cafile=\/run\/secrets\/source_ca/);
  assert.doesNotMatch(transformed, /COPY|^ENV |trusted=yes|Verify-Peer=false|DOCKER_HUB_TOKEN/m);
});
