# ADR 0003 — Registry metadata decoding

Status accepted.

Keep registry response decoding in `upkeep-registry`. The npm decoder accepts a body of at most 64 MiB and projects the full response onto version keys and their publication timestamps. It reuses `node-semver` for parsing and ordering, and checks the response package name against the requested name. A timestamp entry alone does not establish that a release is available.

Accept response bytes so the decoder can be exercised with a trimmed recording of [npm's is-number metadata](https://registry.npmjs.org/is-number) and can be used by a future bounded HTTP client. Publication timestamps are preserved as supplied with missing entries represented explicitly. Timestamp validation and minimum release age belong to a later increment.

PyPI project metadata identifies releases by file. Omit empty and fully yanked versions. Keep upload timestamps for all available files so a newly uploaded distribution restarts the minimum-age interval. Unknown upload times cannot establish eligibility. The fixture projects two releases from the [PyPI JSON API example](https://docs.pypi.org/api/json/).

Use jiff for offset-aware instants and ureq with rustls and bundled public trust anchors for synchronous HTTPS. Restrict requests to fixed registry origins, disable redirects, and bound total request time and body bytes. Replays use the same decoders and an explicit evaluation instant.

The inspection CLI can replay the same HTTP request paths against a local recording server with `--replay-port`. The crates.io fixture projects the identity, repository and version fields of the [upstream package lookup snapshot](https://github.com/rust-lang/crates.io/blob/main/src/tests/routes/crates/snapshots/integration__routes__crates__read__show-2.snap). Its redacted upload times produce unknown age.

The public npm fetch limit was initially increased from 8 MiB to 24 MiB after a portfolio scan measured the TypeScript full packument at 16,080,931 bytes. A later scan measured Vite at 39,075,002 bytes across 776 versions; its abbreviated response was 2,384,704 bytes and omitted all publication timestamps. The 64 MiB budget accommodates that history with bounded headroom. The decoder projects only fields needed for release planning, and planning transfers the fetched body to publication evidence without copying the packument. Other registries and private endpoints retain the 8 MiB fetch limit. The preparation metadata aggregate budget remains unchanged.
