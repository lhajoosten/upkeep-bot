# Security policy

## Report a vulnerability privately

Email the [project maintainer](mailto:lhajoosten@outlook.com) with the subject **Upkeep security report**. Keep details out of public issues, pull requests and CI logs. If GitHub offers **Report a vulnerability** on the [Security page](https://github.com/lhajoosten/upkeep-bot/security), you can use that private channel instead.

Include the following information when available.

- The affected Upkeep version, commit or container digest and how you ran it.
- The impact, the permissions involved and whether the problem occurs during scanning, preparation, publishing or CI.
- Minimal reproduction steps using synthetic manifests, a disposable repository and placeholder credentials.
- A safe way to reach you for follow-up.

Never send tokens, private keys, signed URLs, private package contents or unredacted logs. If a credential was exposed, revoke or rotate it immediately and review provider audit logs. Pause affected publishing jobs until you understand which repositories and branches may have changed.

## Versions and fixes

Check the [latest stable release](https://github.com/lhajoosten/upkeep-bot/releases/latest) and identify any affected older versions you know about. Report suspected problems even if you cannot reproduce them on the latest release. For rolling images, include the immutable digest or full source revision because the `edge` tag moves.

The maintainer can coordinate reproduction, fixes and disclosure with the reporter privately. There is no guaranteed response time or backport schedule. Follow [security advisories](https://github.com/lhajoosten/upkeep-bot/security/advisories) and [release notes](https://github.com/lhajoosten/upkeep-bot/releases) for published fixes. Verify [image provenance](docs/container-evidence.md) before upgrading.

## Running Upkeep safely

Start with an offline scan of a read-only checkout. Keep feed credentials outside the repository. Isolate package resolution from publishing credentials and restrict the publishing identity to its target. See [trust boundaries and recovery](docs/operational-readiness.md#trust-boundaries-and-recovery).

For a dependency advisory in your own project, see [advisory assessment](docs/advisories.md). Use the private channel above if Upkeep itself mishandles the advisory in a way that could expose users to harm.
