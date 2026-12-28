# Releasing

[Documentation index](README.md)

## Contents

- [When to release](#when-to-release)
- [Prepare a version](#prepare-a-version)
- [How a release is published](#how-a-release-is-published)
- [Recover a draft](#recover-a-draft)
- [Protect the signing key](#protect-the-signing-key)

## When to release

A change that touches only documentation is merged without a version or a tag. A push to `develop` that changes only Markdown, `docs/`, `.github/`, `LICENSE` or `VERSION` starts no GitHub Actions run. A tag always runs every check, so create one only when the software changes.

## Prepare a version

1. Write `docs/releases/X.Y.Z.md`. Copy the first four lines from the previous version and change the version and date: title, blank line, date line, blank line. The text after them becomes the GitHub Release description.
2. Add the version at the top of the table in [CHANGELOG.md](../CHANGELOG.md) with a one-line summary.
3. Remove the finished items from the [roadmap](../ROADMAP.md).
4. Set the version in the `[workspace.package]` section of `Cargo.toml` and run `cargo update --workspace --offline`, so that `Cargo.lock` follows. It must equal `VERSION` and the tag.

The release stops before the tests if the notes file is missing or CHANGELOG.md does not link to it, or the versions differ.

## How a release is published

A `vX.Y.Z` tag runs [release.yml](../.github/workflows/release.yml). CI builds and tests the artifacts, then the workflow builds or reuses the image and records its digest. It signs the assets, creates or resumes a draft, checks the exact asset list and hashes, tests an anonymous image pull, and publishes the draft.

The private signing key belongs only in the GitHub Actions repository secret `FORMALYS_SIGNING_KEY`, used only by the release job in the `release` environment. Never put it in the repository or print it. Test kits use `-test` names and a disposable key, not the production key. See [testing](testing.md).

## Recover a draft

To recover an incomplete draft, rerun the workflow for the same tag. It uploads missing assets and compares every remote asset with the rebuilt local file before publishing. Existing mismatched or extra assets cause verification to fail; investigate and correct the draft before rerunning. An already published release is refused. An existing image tag is reused only when its commit and kit hash match.

For the public key fingerprint and manual verification commands, see [upgrades](upgrades.md#signed-updates-031-and-later).

## Protect the signing key

Anyone who can push a `v*` tag can run the release job with the workflow file from that tag. Protect the key with two GitHub settings: give the `release` environment a required reviewer and limit its deployments to `v*` tags, and add a tag ruleset so that only maintainers can create `v*` tags.

The image job pushes only a `build-<commit>` tag. The `vX.Y.Z` image tag is added after the assets are signed and checked.
