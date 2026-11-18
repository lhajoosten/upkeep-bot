# ADR 0003 — Registry metadata decoding

Status accepted.

Keep registry response decoding in `upkeep-registry`. The npm decoder accepts a body of at most 8 MiB and projects the full response onto version keys and their publication timestamps. It reuses `node-semver` for parsing and ordering, and checks the response package name against the requested name. A timestamp entry alone does not establish that a release is available.

Accept response bytes so the decoder can be exercised with a trimmed recording of [npm's is-number metadata](https://registry.npmjs.org/is-number) and can be used by a future bounded HTTP client. Publication timestamps are preserved as supplied with missing entries represented explicitly. Timestamp validation and minimum release age belong to a later increment.
