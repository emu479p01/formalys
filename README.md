# Formalys

![Formalys — Form and records studio built with Rust](docs/brand/cover.png)

Formalys is a Rust framework for business applications. You describe tables, forms, permissions, scripts, views and reports in a browser Designer. Formalys provides the sign-in, access control, data engine, audit, files, import and export, and installation around them.

The 1.0 line is for fresh installs only. It does not upgrade databases made by 0.x versions.

## System prerequisites

| Path | You need |
|---|---|
| Compose kit | Linux x86_64, Docker Engine with Compose v2 |
| Home kit | Linux x86_64, `python3`, OpenSSL, `curl`, `flock` |
| Build from source | Stable Rust (edition 2024), a C compiler, `musl-tools` and the `x86_64-unknown-linux-musl` target |

## Get started

- [Home kit](deploy/home/README.md): install, start, back up, restore and update without Docker
- [Compose kit](deploy/compose/README.md): the same with Docker Compose

Build a Home kit from source:

```bash
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
scripts/package-home.sh "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/formalys-web" "$(cat VERSION)" dist
```

## Documentation

The [documentation index](docs/README.md) lists every page by task.

- [Changelog](CHANGELOG.md): every version and its release notes
- [Roadmap](ROADMAP.md): what is planned next

## License

Formalys is licensed under the [MIT License](LICENSE).
