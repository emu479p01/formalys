# Formalys

Formalys is a Rust form and records studio. Each app has a saved form that you design in an HTTPS web studio, and its records can be searched, reported on and transferred as CSV or JSON. Apps can share versioned ISV form cores with their own LOC, DEV and CUS layers, and app admins manage viewer access.

Formalys is a sandbox for synthetic data. It is not production hosting yet, and it does not connect to EMU. Design changes happen only in `DEV`; `UAT` and `PROD` instances are read-only for designers. [Formalys vs EMU Framework](docs/parity.md) lists coverage, gaps and verification.

## What it does

- **Form designer:** design fields, choices and references per app, with form history and restore. See the [web guide](docs/web.md).
- **Records:** create, edit, search, sort and filter records, then print a report or download it as CSV. See the [web guide](docs/web.md) and [records contract](docs/records.md).
- **Saved views:** save a search, sort and value filter per app for everyone to reopen. See the [web guide](docs/web.md#saved-views-013).
- **Transfer:** export JSON packages and import JSON or CSV with single-use preview tokens. See [records](docs/records.md).
- **Roles and app admin:** `DEV` designers, viewers, editor grants and viewer lifecycle, with per-environment rules. See [roles and permissions](docs/web.md#roles-and-permissions).
- **Shared form cores:** versioned ISV cores bound to apps, layer history and impact checks before a change. See [shared form cores](docs/shared-form-cores.md) and [portable cores](docs/portable-cores.md).
- **My access and sessions:** a read-only access summary, and sign-out of your other sessions. See [My access](docs/web.md#my-access-panel-025).
- **Public access:** Cloudflare Tunnel, Tailscale Serve, Caddy or direct HTTPS, and several instances on one server. See [public access](docs/public-access.md).

SSO account checks (`sso-preflight` and `sso-link-*`) are operator-only. There is no SSO login yet. See [SSO preflight](docs/sso-preflight.md) and [SSO links](docs/sso-links.md).

## System prerequisites

| Path | You need |
|---|---|
| Compose kit | Linux x86_64, rootful Docker Engine with Compose v2, `curl` |
| Native launcher | Linux x86_64, `python3`, OpenSSL, `curl`, `flock` |
| Build from source | Stable Rust (edition 2024), a C compiler for bundled SQLite; for kit binaries the `x86_64-unknown-linux-musl` target and `musl-tools` |

Each kit guide has the full list and checks: [Compose kit](deploy/compose/README.md) (in Thai, section 1) and [native launcher](deploy/home/README.md).

## Get started

Use synthetic data only. The commands below run on the server where you install Formalys.

### A. Docker Compose kit

```bash
tar -xzf formalys-compose-0.30.0-linux-x86_64.tar.gz
cd formalys-compose-0.30.0-linux-x86_64
docker compose -p formalys-home up -d --build --wait
docker compose -p formalys-home exec -T formalys ./formalys-home key
```

Full guide: [deploy/compose/README.md](deploy/compose/README.md) (in Thai). Build the archive first with [path C](#c-build-from-source) if you do not have it.

### B. Native launcher

```bash
tar -xzf formalys-home-0.30.0-linux-x86_64.tar.gz
cd formalys-home-0.30.0-linux-x86_64
./formalys-home init
./formalys-home start
./formalys-home key
```

Full guide: [deploy/home/README.md](deploy/home/README.md). The launcher keeps its state in `$HOME/.local/share/formalys-home`.

### C. Build from source

```bash
rustup target add x86_64-unknown-linux-musl
cargo test --locked
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
scripts/package-compose.sh "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/formalys-web" 0.30.0 dist
scripts/test-compose.sh dist/formalys-compose-0.30.0-linux-x86_64.tar.gz
```

`scripts/package-home.sh` takes the same binary and builds the native archive. The checks are in [testing](docs/testing.md), and the legacy CLI sandbox is in [cli](docs/cli.md).

Two more options, each in one line:

- **Public access:** reach the studio through a tunnel or proxy, see [public access](docs/public-access.md).
- **Several instances on one server:** run DEV, UAT and PROD side by side, see [several instances on one server](docs/public-access.md#several-instances-on-one-server-0300).

## Update to 0.30

Version 0.30 lets one server run several instances. It adds `FORMALYS_INSTANCE` (default `home`) and `FORMALYS_ENV` (default `DEV`), which the launcher and the Compose kit store at `init`. The web schema stays at **10**, so there is no database migration, and existing state keeps working with no change to its data or volume.

Native launcher (from the 0.29 kit):

```bash
./formalys-home stop
./formalys-home backup
# Replace formalys-home and formalys-web in the kit directory with the 0.30 files, then:
./formalys-home start
./formalys-home status
```

Docker Compose kit (from the 0.29 kit):

```bash
docker compose -p formalys-home stop formalys
docker compose -p formalys-home run --rm --no-deps formalys backup
# Unpack the 0.30 kit in a new folder and copy your .env into it. The project stays formalys-home
# (the default for instance home); a 0.29 .env with FORMALYS_PROJECT=formalys-home also works.
docker compose -p formalys-home up -d --build --wait
```

Check that `status` (or the health check) reports `"instance":"home"` and `"env":"DEV"` with your origin. Do not set `FORMALYS_INSTANCE` or `FORMALYS_ENV` on existing 0.29 state unless they are `home` and `DEV`. Keep the backup and the 0.29 kit until the instance has been checked. Older upgrade paths are in [docs/upgrades.md](docs/upgrades.md) and the [release notes](CHANGELOG.md).

## Documentation

- [Web guide](docs/web.md): the studio, records, app administration, roles and permissions
- [Web contract](docs/web-contract.md): HTTPS API routes, response shapes and errors
- [Records](docs/records.md): records, JSON and CSV transfer, reports and their contract
- [Public access](docs/public-access.md): Cloudflare Tunnel, Tailscale Serve, Caddy, direct HTTPS and several instances
- [Shared form cores](docs/shared-form-cores.md): ISV cores, app layers and field layer history
- [Portable cores](docs/portable-cores.md): moving cores between installations and impact checks
- [Stable field IDs](docs/stable-field-ids.md): field identity from schema 7
- [SSO preflight](docs/sso-preflight.md) and [SSO links](docs/sso-links.md): operator SSO account checks
- [Architecture](docs/architecture.md): foundation decisions
- [Command contract](CONTRACT.md): the DEV sandbox command interface
- [Legacy CLI sandbox](docs/cli.md): simulated actors and an isolated example
- [Testing](docs/testing.md): verification commands and what the checks cover
- [Upgrades](docs/upgrades.md): upgrade notes for older versions and offline backup verification
- [Compose kit](deploy/compose/README.md) (in Thai) and [native launcher](deploy/home/README.md): setup, operation, backup and recovery
- [Formalys vs EMU Framework](docs/parity.md): coverage, gaps and verification against EMU 1.4.8
- [Original 0.1 CLI study](docs/parity-0.1.md): the first comparison, for the legacy CLI

## Release notes

Every version, from 0.1.0 to the current release, is in [CHANGELOG.md](CHANGELOG.md).

## License

Formalys is licensed under the [MIT License](LICENSE).
