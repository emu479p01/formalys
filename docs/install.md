# Install Formalys

[Documentation index](README.md)

Choose a kit, check what it needs, then follow its guide. Both kits run the same Formalys server.

## Contents

- [Choose a kit](#choose-a-kit)
- [Before you start](#before-you-start)
- [Install](#install)
- [After the first sign-in](#after-the-first-sign-in)
- [Build from source](#build-from-source)

## Choose a kit

| Kit | Choose it when | You need |
|---|---|---|
| [Home](../deploy/home/README.md) | You want to run Formalys without Docker, or use [Claude Code on the server](ai-server-setup.md) | Linux x86_64, `python3`, OpenSSL, `curl`, `flock`. Claude Code on the server has [its own requirements](ai-server-setup.md) |
| [Compose](../deploy/compose/README.md) | You already run services with Docker | Linux x86_64, Docker Engine with Compose v2 |

## Before you start

- **Fresh install only.** The 1.x line does not read or upgrade data from 0.x. See [Moving to 1.0](upgrades.md#moving-to-10).
- **Choose the HTTPS address** people will open. Formalys always serves HTTPS and accepts requests only for that address.
- **Choose the environment.** Apps are designed in `DEV`. `UAT` and `PROD` receive them as packages.
- **Read [Public access](public-access.md)** before you make an instance reachable from other computers. It lists what was tested and what was not.

## Install

1. Download the kit from the [latest release](https://github.com/emu479p01/formalys/releases/latest): `formalys-home-VERSION-linux-x86_64.tar.gz` or `formalys-compose-VERSION-linux-x86_64.tar.gz`, with its `.sha256` file.
2. Follow the guide of your kit: [Home](../deploy/home/README.md) or [Compose](../deploy/compose/README.md). It starts with checking the download.
3. Trust the instance's certificate on each computer that opens it, then sign in as the first owner. The guide shows how.

## After the first sign-in

| Next step | Page |
|---|---|
| Make a first backup and export the keys | [Backups and restore](backups.md) |
| Allow updates from the browser | [Home](../deploy/home/README.md#update) or [Compose](../deploy/compose/README.md#apply-an-offline-update) |
| Turn on AI, if you want it | [AI chat](ai-chat.md) and [AI assistant](ai-assistant.md) |
| Find a command again | [Commands](commands.md) |

## Build from source

You need stable Rust (edition 2024), a C compiler, `musl-tools` and the `x86_64-unknown-linux-musl` target. From the repository root, build a Home kit into `dist`:

```bash
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
scripts/package-home.sh "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/formalys-web" "$(cat VERSION)" dist
```

To check a change before you contribute it, see [Testing](testing.md).
