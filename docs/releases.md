# Release maintenance

A `vX.Y.Z` tag runs [release.yml](../.github/workflows/release.yml). CI builds and tests the artifacts, then the workflow builds or reuses the image and records its digest. It signs the assets, creates or resumes a draft, checks the exact asset list and hashes, tests an anonymous image pull, and publishes the draft.

The private signing key belongs only in the GitHub Actions repository secret `FORMALYS_SIGNING_KEY`, used only by the release job in the `release` environment. Never put it in the repository or print it. Test kits use `-test` names and a disposable key, not the production key. See [testing](testing.md#update-tests-031).

To recover an incomplete draft, rerun the workflow for the same tag. It uploads missing assets and compares every remote asset with the rebuilt local file before publishing. Existing mismatched or extra assets cause verification to fail; investigate and correct the draft before rerunning. An already published release is refused. An existing image tag is reused only when its commit and kit hash match.

For the public key fingerprint and manual verification commands, see [upgrades](upgrades.md#signed-updates-031-and-later).

Anyone who can push a `v*` tag can run the release job with the workflow file from that tag. Protect the key with two GitHub settings: give the `release` environment a required reviewer and limit its deployments to `v*` tags, and add a tag ruleset so that only maintainers can create `v*` tags.

The image job pushes only a `build-<commit>` tag. The `vX.Y.Z` image tag is added after the assets are signed and checked.
