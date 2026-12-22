# Testing

[Documentation index](README.md)

Every check runs once, at the place listed here. Do not repeat a check whose result is already reported for the same commit.

| Where | What |
|---|---|
| Any branch, before a commit | `scripts/check.sh lint`, plus the tests of the part you changed, for example `cargo test --test data_records` |
| Before a merge into `develop` | `scripts/check.sh test` |
| `develop` (GitHub Actions) | lint and all tests. The static build and the Home, Compose and Docker suites follow when the push changes the installer, the update runner, the database schema or dependencies |
| A `vX.Y.Z` tag (GitHub Actions) | everything, from an empty cache |

A push that changes only documentation or `.github/` starts no run, and a newer push stops the run before it. After changing the steps of a workflow, start the full run by hand if you want to test them before the next tag: `gh workflow run CI --ref develop`.

Browser suites are in `tests/ui`. They start a real server on a temporary directory:

```bash
node --test tests/ui/*.test.mjs
python3 tests/ui/e2e_work.py
```

The parity baseline against EMU 1.4.8 is described in [tests/parity/README.md](../tests/parity/README.md).

All tests use synthetic data. Build output belongs in the Cargo target directory and never in the repository.
