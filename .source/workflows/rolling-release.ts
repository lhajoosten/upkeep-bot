import { artifact, defineWorkflow, manual, push, setup } from "@tanstack-source/ci";

const provider = "fc555a5265bc90d4d0d2b02a8e33540d71f15b2c";
const providerPath = ".rolling-release-provider";
const checkout = {
  depth: 0,
  extra: [{ repo: "lhajoosten/rolling-release", ref: provider, path: providerPath }],
};
const egress = ["source.tanstack.com", "registry.npmjs.org", "nodejs.org"];
const rust = "rust:1.100.0-trixie@sha256:1e626a07e55b67d7fe19de7a590519e0cf4b75cf3788b058fa75cf4d599d9b5a";

export default defineWorkflow("rolling-release", {
  on: [push({ branches: ["main"], skipCiPushes: true }), manual({ inputs: {} })],
  cancelOlderRuns: false,
}).job("plan", {
  // Source requires this permission to list pulls from a protected job.
  // The Upkeep adapter permits only GET requests to this repository.
  permissions: { pulls: "create" },
  size: "small",
  timeoutMinutes: 10,
  image: rust,
  checkout,
  egress: [...egress, "index.crates.io", "static.crates.io"],
  concurrency: { group: "rolling-release-proposal", cancelInProgress: false },
  dependencyCache: false,
  taskCache: false,
  steps: [
    setup.node({ version: "26.15.1" }),
    {
      name: "Generate the proposal using the protected Source transport",
      do: async (ctx) => {
        if (
          ctx.trust !== "protected" ||
          ctx.ref !== "refs/heads/main" ||
          (ctx.event !== "manual" && ctx.event !== "push") ||
          ctx.env.TSS_REPO !== "lhajoosten/upkeep-bot"
        )
          throw Error("Expected protected Upkeep main");
        if (ctx.event === "push") {
          if (!ctx.before || !/^[a-f0-9]{40}$/.test(ctx.before)) throw Error("Missing push base");
          await ctx.sh`git merge-base --is-ancestor ${ctx.before} ${ctx.head}`;
          const diff = await ctx.sh.nothrow`git diff --quiet ${ctx.before} ${ctx.head} -- .rolling-release/review.json`;
          if (diff.code === 1) return;
          if (diff.code !== 0) throw Error("Unreadable release range");
        }
        await ctx.sh`git fetch --no-tags --no-write-fetch-head origin 'refs/tags/*:refs/tags/*'`;
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`;
        await ctx.sh`if ! git symbolic-ref -q HEAD >/dev/null; then git switch -c main; fi`;
        const mode = ctx.event === "manual" ? "preview" : "push";
        await ctx.sh`RR_EXPECTED_SHA=${ctx.head} bash examples/integrations/plan.sh ${providerPath} ${provider} ${mode}`;
      },
    },
  ],
}).job("publish", {
  permissions: { push: ["tags"], pulls: "create" },
  size: "small",
  timeoutMinutes: 10,
  checkout,
  egress,
  dependencyCache: false,
  taskCache: false,
  concurrency: { group: "rolling-release-publication", cancelInProgress: false },
  steps: [
    setup.node({ version: "26.15.1" }),
    {
      name: "Verify and publish the merged App release",
      do: async (ctx) => {
        if (
          ctx.trust !== "protected" ||
          ctx.ref !== "refs/heads/main" ||
          ctx.env.TSS_REPO !== "lhajoosten/upkeep-bot"
        ) throw Error("Expected protected Upkeep main");
        if (ctx.event === "manual") return;
        if (ctx.event !== "push" || !ctx.before || !/^[a-f0-9]{40}$/.test(ctx.before))
          throw Error("Missing push base");
        const diff = await ctx.sh.nothrow`git diff --quiet ${ctx.before} ${ctx.head} -- .rolling-release/review.json`;
        if (diff.code === 0) return;
        if (diff.code !== 1) throw Error("Unreadable release range");
        await ctx.sh`test "$(git log -1 --format=%P)" = ${ctx.before}`;
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`;
        await ctx.sh`git fetch --no-tags --no-write-fetch-head origin 'refs/tags/*:refs/tags/*'`;
        await ctx.sh`if ! git symbolic-ref -q HEAD >/dev/null; then git switch -c main; fi`;
        await ctx.sh`RR_EXPECTED_SHA=${ctx.head} bash examples/integrations/plan.sh ${providerPath} ${provider} publish`;
        await artifact({
          name: "release-evidence",
          paths: ["release-receipt.json", ".rolling-release/review.json"],
          retentionDays: 90,
        }).do(ctx);
      },
    },
  ],
});
