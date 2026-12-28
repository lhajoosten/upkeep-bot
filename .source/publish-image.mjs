import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const products = new Map([
  ["rolling-release", "Rolling Release"],
  ["lint-gate", "Lint Gate"],
  ["upkeep-bot", "Upkeep Bot"],
]);
const sha = /^[a-f0-9]{40}$/;
const digest = /^sha256:[a-f0-9]{64}$/;
export function target(name, tag, landing) {
  assert(products.has(name), "Unsupported project");
  assert.match(tag, /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/);
  assert.match(landing, sha);
  const repo = "lhajoosten/" + name;
  const image = "docker.io/" + repo;
  return {
    name,
    repo,
    tag,
    landing,
    image,
    ref: image + ":" + tag,
    url: "https://source.tanstack.com/@" + repo,
  };
}

async function get(url) {
  const response = await fetch(url, {
    redirect: "error",
    credentials: "omit",
    signal: AbortSignal.timeout(20000),
  });
  return { status: response.status, data: await response.json() };
}
async function source(t, path) {
  const { status, data } = await get("https://source.tanstack.com/api/v1/repos/" + t.repo + path);
  assert.equal(status, 200, "Missing public Source evidence for " + path);
  return data;
}

export function hubDigest(t, { status, data }) {
  if (status === 404) {
    assert.deepEqual(data.errinfo, { namespace: "lhajoosten", repository: t.name, tag: t.tag });
    return null;
  }
  assert.equal(status, 200);
  assert.equal(data.name, t.tag);
  assert.match(data.digest, digest);
  return data.digest;
}
async function current(t) {
  return hubDigest(
    t,
    await get("https://hub.docker.com/v2/repositories/" + t.repo + "/tags/" + t.tag),
  );
}

export function checkEvidence(t, number, tree, pr, head, release) {
  assert.equal(pr.number, number);
  assert.equal(pr.state, "merged");
  assert.equal(pr.draft, false);
  assert.equal(pr.base, "main");
  assert.equal(pr.head, "release/next");
  assert.equal(pr.author, "tanstack-source");
  assert.equal(pr.headRepo, t.repo);
  assert.equal(pr.mergeCommitSha, t.landing);
  assert.equal(pr.title, "chore(release): prepare " + t.tag);
  assert.match(pr.headSha, sha);
  assert.equal(head.sha, pr.headSha);
  assert.equal(head.tree, tree);
  assert.equal(release.targetOid, t.landing);
  assert.equal(release.tag, t.tag);
  assert.equal(release.name, t.tag);
  assert.equal(release.draft, false);
  assert.equal(release.prerelease, false);
  assert.equal(typeof pr.body, "string");
  assert(pr.body.startsWith("## " + t.tag + "\n"));
  assert.equal(pr.body, release.body);
}

// Do not inherit checkout credentials, rewrite rules or replacement refs.
const gitEnv = {
  PATH: process.env.PATH,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_SSL_CAINFO: process.env.GIT_SSL_CAINFO || process.env.SSL_CERT_FILE,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_TERMINAL_PROMPT: "0",
  HTTPS_PROXY: process.env.HTTPS_PROXY,
  NO_PROXY: process.env.NO_PROXY,
};
function git(cwd, ...args) {
  return execFileSync(
    "git",
    ["--no-replace-objects", "-c", "http.followRedirects=false", ...args],
    { cwd, env: gitEnv, encoding: "utf8", timeout: 120000, maxBuffer: 16000000 },
  ).trim();
}
function review(t, root) {
  const value = (...args) => git(root, ...args);
  value("merge-base", "--is-ancestor", t.landing, "refs/remotes/origin/main");
  assert.equal(
    value("for-each-ref", "--format=%(objectname)", "refs/tags/" + t.tag),
    t.landing,
    "Missing or conflicting Source tag " + t.tag,
  );
  const record = ".rolling-release/review.json";
  const data = JSON.parse(value("show", t.landing + ":" + record));
  assert.equal(data.schema, 1);
  assert.equal(data.provider, "source");
  assert.equal(data.branch, "main");
  assert.equal(data.repository, t.repo);
  assert.equal("v" + data.version, t.tag);
  assert.match(data.source, sha);
  assert.equal(value("show", "-s", "--format=%P", t.landing), data.source);
  assert(Array.isArray(data.changes) && data.changes.length > 0);
  const files =
    t.name === "rolling-release"
      ? ["CHANGELOG.md", "package.json"]
      : ["CHANGELOG.md", "Cargo.lock", "Cargo.toml"];
  assert.deepEqual(
    data.files.map((f) => f.path),
    files,
  );
  assert.deepEqual(value("diff", "--name-only", data.source, t.landing).split("\n"), [
    record,
    ...files,
  ]);
  for (const file of data.files) {
    const bytes = execFileSync(
      "git",
      ["--no-replace-objects", "show", t.landing + ":" + file.path],
      { cwd: root, env: gitEnv, maxBuffer: 16000000 },
    );
    assert.equal(createHash("sha256").update(bytes).digest("hex"), file.sha256);
  }
  const subject = value("show", "-s", "--format=%s", t.landing);
  const number = Number(/\(#([1-9]\d*)\)$/.exec(subject)?.[1]);
  assert(Number.isSafeInteger(number));
  assert.equal(subject, "chore(release): prepare " + t.tag + " (#" + number + ")");
  return { number, tree: value("rev-parse", t.landing + "^{tree}") };
}
async function verify(t, root) {
  const { number, tree } = review(t, root);
  const pr = await source(t, "/pulls/" + number);
  assert.match(pr.headSha, sha);
  const head = await source(t, "/commits/" + pr.headSha);
  const release = await source(t, "/releases/tags/" + t.tag);
  checkEvidence(t, number, tree, pr, head, release);
  assert.equal(
    git(root, "ls-remote", "--tags", t.url + ".git", "refs/tags/" + t.tag),
    t.landing + "\trefs/tags/" + t.tag,
  );
}

// Keep the release payload immutable. The two build adapters below affect
// tool installation only and never take files from the current worktree.
export function recipe(t, original, manager) {
  if (t.name === "rolling-release") {
    assert.match(manager, /^pnpm@12\.\d+\.\d+$/);
    assert.match(original, /^RUN npm install --global pnpm@12\.\d+\.\d+$/m);
    return original.replace(
      /^RUN npm install --global pnpm@12\.\d+\.\d+$/m,
      "RUN npm install --global " + manager,
    );
  }
  if (t.name === "upkeep-bot") return original;
  const copy = "COPY --chmod=755 lint-gate /usr/local/bin/lint-gate";
  assert(original.includes(copy));
  return [
    "FROM rust:1.100.0-slim-bookworm@sha256:bb875b0f8ce726053e259034848c471840e96bfe591fd52556178ae9a05e6126 AS compiler",
    "WORKDIR /build",
    "RUN apt-get update && apt-get install -y --no-install-recommends g++ && rm -rf /var/lib/apt/lists/*",
    "COPY Cargo.toml Cargo.lock ./",
    "COPY src/ src/",
    "RUN cargo build --locked --release --bin lint-gate",
    original.replace(
      copy,
      "COPY --from=compiler --chmod=755 /build/target/release/lint-gate /usr/local/bin/lint-gate",
    ),
  ].join("\n");
}
// Source intercepts HTTPS. Mount its per-job trust bundle only while a
// networked RUN executes. Never copy the bundle into a layer or build context.
export function hostedRecipe(text) {
  const ca = "/run/secrets/source_ca";
  const env = [
    "SSL_CERT_FILE",
    "NODE_EXTRA_CA_CERTS",
    "npm_config_cafile",
    "CARGO_HTTP_CAINFO",
    "CURL_CA_BUNDLE",
  ]
    .map((key) => key + "=" + ca)
    .join(" ");
  const apt =
    "find /etc/apt -type f \\( -name '*.list' -o -name '*.sources' \\) -exec sed -i 's|http://|https://|g' {} + && ";
  const commands = text.replaceAll("apt-get ", "apt-get -o Acquire::https::CaInfo=" + ca + " ");
  return commands.replace(/^RUN (.*)$/gm, (_, cmd) => {
    const step = cmd.startsWith("apt-get ") ? apt + cmd : cmd;
    return (
      "RUN --mount=type=secret,id=source_ca,required=true,mode=0444 export " + env + " && " + step
    );
  });
}

// In a native job only the short-lived Source placeholder may reach the CLI.
// Its backing value stays at the forge, bound to the registry auth endpoints.
export function requireWriter(t, env) {
  assert.equal(env.TSS_REPO, t.repo);
  assert(env.TANSTACK_SOURCE_JOB_ID && env.SOURCE_BUILD_CA);
  assert.match(
    env.DOCKER_HUB_TOKEN ?? "",
    /^tss_ph_[A-Za-z0-9]{40}$/,
    "Missing protected Docker Hub writer. Image was not pushed.",
  );
}

function login(t) {
  requireWriter(t, process.env);
  try {
    execFileSync("docker", ["login", "--username", "lhajoosten", "--password-stdin"], {
      input: process.env.DOCKER_HUB_TOKEN + "\n",
      stdio: ["pipe", "ignore", "ignore"],
      timeout: 60000,
    });
  } catch {
    throw Error(
      "Docker Hub login rejected. Check the Source egress audit and registry write support.",
    );
  }
}

function prepare(t, root, dir) {
  const file = t.name === "rolling-release" ? "container/Dockerfile" : "Dockerfile";
  const archive = join(dir, "context.tar");
  const paths = t.name === "lint-gate" ? ["Dockerfile", "src", "Cargo.toml", "Cargo.lock"] : [];
  git(root, "archive", "--output=" + archive, t.landing, ...paths);
  const context = mkdtempSync(join(dir, "context-"));
  execFileSync("tar", ["-xf", archive, "-C", context]);
  const manager =
    t.name === "rolling-release"
      ? JSON.parse(readFileSync(join(context, "package.json"), "utf8")).packageManager
      : undefined;
  const base = recipe(t, readFileSync(join(context, file), "utf8"), manager);
  const content = process.env.SOURCE_BUILD_CA ? hostedRecipe(base) : base;
  const dockerfile = join(dir, "Dockerfile");
  writeFileSync(dockerfile, content);
  return { context, dockerfile, hash: createHash("sha256").update(content).digest("hex") };
}

function docker(...args) {
  return execFileSync("docker", args, {
    encoding: "utf8",
    timeout: 1800000,
    maxBuffer: 16000000,
    stdio: ["ignore", "pipe", "inherit"],
  }).trim();
}
function smoke(t, ref) {
  const [info] = JSON.parse(docker("image", "inspect", ref));
  assert.equal(info.Os, "linux");
  assert.equal(info.Architecture, "amd64");
  assert.match(info.Config.User, /^[1-9]\d*:[1-9]\d*$/);
  const labels = info.Config.Labels;
  assert.equal(labels["org.opencontainers.image.revision"], t.landing);
  assert.equal(labels["org.opencontainers.image.source"], t.url);
  assert.equal(labels["org.opencontainers.image.version"], t.tag);
  assert(
    docker(
      "run",
      "--rm",
      "--network",
      "none",
      "--read-only",
      "--cap-drop",
      "ALL",
      "--security-opt",
      "no-new-privileges",
      info.Id,
      "--help",
    ).length > 0,
  );
  return info.Id;
}
function build(t, { context, dockerfile, hash }) {
  const args = ["--build-arg", "SOURCE_REVISION=" + t.landing];
  if (process.env.SOURCE_BUILD_CA) {
    args.push("--network", "host", "--secret", "id=source_ca,src=" + process.env.SOURCE_BUILD_CA);
  }
  if (t.name === "rolling-release")
    args.push("--build-arg", "TOOL_VERSION=" + t.tag, "--build-arg", "SOURCE_URL=" + t.url);
  if (t.name === "upkeep-bot") args.push("--build-arg", "UPKEEP_VERSION=" + t.tag);
  const labels = {
    title: products.get(t.name),
    revision: t.landing,
    source: t.url,
    version: t.tag,
  };
  for (const [key, value] of Object.entries(labels))
    args.push("--label", "org.opencontainers.image." + key + "=" + value);
  const local = t.name + "-candidate:" + t.landing;
  docker(
    "buildx",
    "build",
    "--load",
    "--platform",
    "linux/amd64",
    "--file",
    dockerfile,
    "--label",
    "io.lhajoosten.dockerfile.sha256=" + hash,
    ...args,
    "--tag",
    local,
    context,
  );
  return smoke(t, local);
}
async function readBack(t, expected, id) {
  assert.match(expected, digest);
  if (id) console.log(JSON.stringify({ pushed: t.ref, digest: expected }));
  const ref = t.image + "@" + expected;
  docker("pull", "--platform", "linux/amd64", ref);
  const found = smoke(t, ref);
  if (id) assert.equal(found, id);
  assert.equal(await current(t), expected, "Check the remote digest before retrying");
  return { ref: t.ref, digest: expected, id: found };
}

export async function publishOnce(t, id, checkSource, lookup, run, confirm) {
  await checkSource();
  assert.equal(await lookup(t), null, "Refusing to overwrite an existing version");
  run("image", "tag", id, t.ref);
  assert.equal(run("image", "inspect", "--format", "{{.Id}}", t.ref), id);
  const result = run("image", "push", t.ref);
  const hash = /digest: (sha256:[0-9a-f]{64})\b/.exec(result)?.[1];
  assert.match(hash, digest, "Unknown push outcome. Inspect Docker Hub before retrying.");
  return confirm(t, hash, id);
}
async function main([mode, name, tag, landing, expected, ...extra]) {
  const t = target(name, tag, landing);
  assert(["--plan", "--build", "--push", "--verify", "--source-push"].includes(mode));
  assert.equal(extra.length, 0);
  if (mode === "--verify") assert.match(expected, digest);
  else assert.equal(expected, undefined);
  const dir = mkdtempSync(join(tmpdir(), "source-image-"));
  try {
    const root = join(dir, "source");
    git(
      dir,
      "clone",
      "--quiet",
      "--no-checkout",
      "--single-branch",
      "--branch",
      "main",
      t.url + ".git",
      root,
    );
    const check = () => verify(t, root);
    await check();
    const existing = await current(t);
    if (mode === "--verify") {
      assert.equal(existing, expected);
      return await readBack(t, expected);
    }
    const input = prepare(t, root, dir);
    if (mode === "--plan")
      return { ref: t.ref, landing, recipe: input.hash, existing, writes: false };
    assert.equal(existing, null, "Version exists. Use --verify with the recorded digest.");
    const id = build(t, input);
    if (mode === "--build") return { id, landing, pushed: false };
    if (mode === "--source-push") login(t);
    return await publishOnce(t, id, check, current, docker, readBack);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
if (import.meta.main) console.log(JSON.stringify(await main(process.argv.slice(2))));
