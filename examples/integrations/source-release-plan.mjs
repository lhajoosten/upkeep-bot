import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [provider, root] = process.argv.slice(2);
const repository = "lhajoosten/upkeep-bot";
if (!provider || !root || process.env.TSS_REPO !== repository) {
  throw new Error("Expected the pinned provider and Upkeep Source checkout");
}
const loadProvider = (relative) => import(pathToFileURL(resolve(provider, relative)).href);
const { createLivePlanPorts } = await loadProvider("src/cli/compose.ts");
const { parseReleasePlanEvidence } = await loadProvider("src/domain/release-plan/evidence.ts");
const { originalObject } = await loadProvider("scripts/source-self.ts");
const { planRelease } = await loadProvider("src/application/plan-release.ts");

const publicApi = "https://source.tanstack.com/api/v1";
const permittedPath = "/repos/" + repository;
const forge = process.env.TSS_FORGE_URL?.replace(/\/$/u, "") ?? publicApi;
const token = process.env.TSS_TOKEN;
delete process.env.TSS_TOKEN;
if (![publicApi, "http://api.tanstack-source.internal/api/v1"].includes(forge)) {
  throw new Error("Unexpected Source forge endpoint");
}

async function readSource(url, options = {}) {
  const path = typeof url === "string" && url.startsWith(publicApi) ? url.slice(publicApi.length) : "";
  if ((path !== permittedPath && !path.startsWith(permittedPath + "/"))
      || (options.method && options.method !== "GET")) {
    throw new Error("Source plan permits only reads on Upkeep");
  }
  const headers = new Headers(options.headers);
  if (token && forge !== publicApi) headers.set("authorization", "Bearer " + token);
  return fetch(forge + path, { ...options, headers, redirect: "error" });
}
const ports = createLivePlanPorts(root, repository, { ROLLING_RELEASE_PROVIDER: "source" }, {
  fetch: readSource,
});
const evidence = parseReleasePlanEvidence(await ports.readEvidence());
if (evidence.source !== process.env.RR_EXPECTED_SHA) {
  throw new Error("The observed Source main differs from the reviewed checkout");
}
for (const pull of evidence.pullRequests) {
  for (const commit of pull.originalCommits) {
    if (await ports.git.readCommit(commit.sha)) continue;
    const url = `https://source.tanstack.com/api/v1/repos/${repository}/commits/${commit.sha}`;
    const response = await readSource(url, { signal: AbortSignal.timeout(15_000) });
    if (!response.ok) throw new Error(`Unable to read original for PR #${pull.number}`);
    const bytes = originalObject(commit.sha, await response.json());
    const actual = execFileSync("git", ["hash-object", "-w", "-t", "commit", "--stdin"], {
      cwd: root,
      encoding: "utf8",
      input: bytes,
    }).trim();
    if (actual !== commit.sha) throw new Error(`Original object mismatch for PR #${pull.number}`);
  }
}
const plan = await planRelease({ ...ports, readEvidence: async () => evidence });
console.log(JSON.stringify(plan, null, 2));
if (plan.status === "blocked") process.exitCode = 1;
