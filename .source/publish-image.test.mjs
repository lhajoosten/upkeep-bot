import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  checkEvidence,
  hostedRecipe,
  hubDigest,
  publishOnce,
  recipe,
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

test("hosted builds retain signed HTTPS repositories and use temporary CA mounts", () => {
  const base = "FROM scratch\nRUN apt-get update && apt-get install -y git\nRUN pnpm install\n";
  const transformed = hostedRecipe(base);
  assert.equal(transformed.match(/--mount=type=secret,id=source_ca,required=true/g).length, 2);
  assert.equal(transformed.match(/Acquire::https::CaInfo=/g).length, 2);
  assert.match(transformed, /npm_config_cafile=\/run\/secrets\/source_ca/);
  assert.doesNotMatch(transformed, /COPY|^ENV |trusted=yes|Verify-Peer=false|DOCKER_HUB_TOKEN/m);
});

test("protected builds use Source's cache without changing reviewed base digests", () => {
  const first = "node:26.13.1-alpine3.24@" + hash;
  const second = "rust:1.100.0-slim-trixie@" + id;
  const before = ["FROM " + first + " AS build", "FROM " + second, "FROM scratch"].join("\n");
  assert.equal(
    hostedRecipe(before),
    [
      "FROM mirror.gcr.io/library/" + first + " AS build",
      "FROM mirror.gcr.io/library/" + second,
      "FROM scratch",
    ].join("\n"),
  );
  for (const ref of [
    "node:latest",
    "ubuntu:24.04@sha256:bad",
    "other/repo:1@" + hash,
    "rust:1@" + hash + " extra",
  ]) {
    assert.throws(() => hostedRecipe("FROM " + ref), /digest-pinned/);
  }
  assert.equal(t.ref, "docker.io/lhajoosten/rolling-release:v1.3.1");
});

test("the nested Docker daemon uses job-local VFS storage without changing network isolation", () => {
  const script = readFileSync(new URL("./source-docker.sh", import.meta.url), "utf8");
  assert(script.includes("--feature containerd-snapshotter=false --storage-driver=vfs"));
  assert(script.includes('--data-root="$work/data"'));
  assert(
    script.includes(
      "--bridge=none --iptables=false --ip6tables=false --ip-forward=false --ip-masq=false",
    ),
  );
  assert(script.includes("{{.Driver}}"));
});

test("the protected builder only exports a smoke-tested image by ID", () => {
  const script = readFileSync(new URL("./source-docker.sh", import.meta.url), "utf8");
  assert.doesNotMatch(script, /--source-push|docker login|docker (image )?push/);
  const build = script.indexOf("node .source/publish-image.mjs --build");
  assert(build > 0);
  assert(script.indexOf('docker image save --output release-image.tar "$id"') > build);
  assert.match(script, /test ! -L release-image.tar/);
});

import { receipt, dispatch, loadArchive } from "./publish-image.mjs";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";

test("one command selects only the current repository or all three in order", async () => {
  const calls = [];
  const send = async (name, dry) => {
    calls.push([name, dry]);
    return name;
  };
  const all = ["rolling-release", "lint-gate", "upkeep-bot"];
  assert.deepEqual(await dispatch(["--publish", "--all"], send), all);
  assert.deepEqual(
    calls,
    all.map((n) => [n, false]),
  );
  assert.equal((await dispatch(["--check"], send)).length, 1);
  assert.equal(calls.at(-1)[1], true);
  for (const args of [[], ["--publish", "other"], ["--all"], ["--check", "--all", "extra"]])
    await assert.rejects(dispatch(args, send));
  assert.equal(calls.length, 4);
});

test("protected exports bind both successful jobs to the exact release", () => {
  const workflow = "rolling-release";
  const run = {
    workflow,
    ref: "refs/heads/main",
    event: "push",
    headSha: landing,
    trust: "protected",
    status: "completed",
    conclusion: "success",
    jobs: [
      { key: "publish", conclusion: "success", outputs: { landing } },
      { key: "docker-hub", conclusion: "success", outputs: { archiveSha256: "a".repeat(64) } },
    ],
  };
  assert.equal(receipt(t, run, workflow), "a".repeat(64));
  const retry = {
    ...run,
    event: "manual",
    inputs: { retryLanding: landing },
    headSha: "2".repeat(40),
  };
  assert.equal(receipt(t, retry, workflow), "a".repeat(64));
  for (const patch of [
    { workflow: "unrelated" },
    { ref: "refs/heads/test" },
    { trust: "trusted" },
    { status: "running" },
    { event: "pull_request" },
    { event: "manual", inputs: { imageCheck: landing } },
    { headSha: "2".repeat(40) },
    { conclusion: "failure" },
    { jobs: [] },
    { jobs: [...run.jobs, run.jobs[1]] },
  ]) {
    assert.throws(() => receipt(t, { ...run, ...patch }, workflow));
  }
  for (const index of [0, 1])
    for (const patch of [{ reusedFrom: {} }, { conclusion: "skipped" }, { outputs: {} }]) {
      const bad = structuredClone(run);
      Object.assign(bad.jobs[index], patch);
      assert.throws(() => receipt(t, bad, workflow));
    }
});

test("an archive cannot change a local tag or bypass its protected checksum", async () => {
  const dir = mkdtempSync(join(tmpdir(), "source-proof-"));
  try {
    const calls = [];
    const run = (...args) => {
      calls.push(args);
      return "Loaded image ID: " + id;
    };
    const make = (tags, annotations = {}) => {
      writeFileSync(join(dir, "manifest.json"), JSON.stringify([{ RepoTags: tags }]));
      writeFileSync(
        join(dir, "index.json"),
        JSON.stringify({ schemaVersion: 2, manifests: [{ digest: id, annotations }] }),
      );
      execFileSync("tar", ["-cf", "release-image.tar", "manifest.json", "index.json"], {
        cwd: dir,
      });
      return createHash("sha256")
        .update(readFileSync(join(dir, "release-image.tar")))
        .digest("hex");
    };
    await assert.rejects(loadArchive(dir, make(["other:latest"]), run), /untagged/);
    await assert.rejects(
      loadArchive(dir, make(null, { "org.opencontainers.image.ref.name": "other:latest" }), run),
    );
    const good = make(null);
    await assert.rejects(loadArchive(dir, "0".repeat(64), run), /checksum/);
    assert.equal(calls.length, 0);
    assert.equal(await loadArchive(dir, good, run), id);
    assert.deepEqual(calls, [["image", "load", "--input", join(dir, "release-image.tar")]]);
    await assert.rejects(
      loadArchive(dir, good, () => "Loaded image ID: " + hash),
      /identity/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
