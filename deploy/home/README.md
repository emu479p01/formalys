# Formalys Home launcher

This directory contains a portable Linux x86-64 Bash launcher for one fixed
synthetic **DEV** Formalys instance:

- origin: `https://formalys.test:18443`
- bind: IPv4 `127.0.0.1` only
- instance: `home`
- initial user: `alice`, designer, app `inventory`

The launcher uses a sibling `formalys-web` binary and the host tools
`python3`, OpenSSL, `curl` and `flock`. It works with Formalys **0.3**, **0.4** and **0.5**
`formalys-web` binaries that keep the `init` / `issue` / `serve` CLI and
public `GET /api/context`. It does not use Docker, does not talk to EMU, and
does not require `sudo` or any system file edits.

This is a local synthetic sandbox. It is not production hosting, not a public
listener, and not an EMU migration.

## Kit layout

Copy these two files into the same private directory on the Home Server:

```text
formalys-home
formalys-web
```

`formalys-web` is the release binary. Do not commit that binary to git.
`formalys-home` looks for `formalys-web` beside itself.

Optional: keep this `README.md` with the kit.

## State directory

By default, private state lives in:

```text
$HOME/.local/share/formalys-home
```

Override it with an absolute `FORMALYS_HOME` path for isolated tests. The
launcher creates the directory with mode `0700` and files with a restrictive
umask.

State includes the SQLite database, the server certificate and key, the public
CA certificate `tls/ca.crt`, the local designer key file, runtime PID identity
and stopped backups. The launcher stores **only the public CA certificate**.
It generates a local CA, signs a SAN certificate for `formalys.test`, then
discards the CA private key.

Re-running `init` does not overwrite the database, certificates or designer
key, and does not rotate the key.

## Commands

Run these on the Home Server from the kit directory:

```bash
./formalys-home init
./formalys-home start
./formalys-home status
./formalys-home key
./formalys-home backup
./formalys-home stop
```

| Command | Behaviour |
|---|---|
| `init` | Create the database, local TLS material and the initial `alice` designer key for `inventory`. Safe to re-run: existing state is left unchanged. |
| `start` | Start `formalys-web serve` detached on `127.0.0.1:18443`. After a reboot, run `start` again. |
| `status` | If the owned process is running, fetch `GET /api/context` with verified HTTPS. |
| `stop` | Signal the server only after verifying the owned PID, `/proc` start time, executable and exact database path. |
| `backup` | Copy the stopped database, and any SQLite sidecar files, into a new `backups/formalys-<UTC time>` directory under the state directory. Refuses while the server or its port is live. |
| `key` | Print the local designer key. This is the only command that prints the key. |

`status` uses:

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert "$FORMALYS_HOME/tls/ca.crt" \
  https://formalys.test:18443/api/context
```

Replace `$FORMALYS_HOME` with the actual state directory. Certificate
verification stays on.

The designer key is written to a `0600` file during `init` and is never
logged. Do not paste it into chat, tickets or shell history files you share.

## Manual upgrade from 0.4 to 0.5 with the same state

Use this to move the Home kit from a 0.4 `formalys-web` to a 0.5 binary on the same database, keys and certificates. Nothing is re-initialised, and the designer key does not change. Run these from the kit directory:

1. Stop the server with `./formalys-home stop`, then run `./formalys-home status` and confirm it reports no running server.
2. Back up while stopped with `./formalys-home backup`. Note the `backup: <dir>` path it prints, under `$FORMALYS_HOME/backups/`.
3. Keep the 0.4 binary: move the current `formalys-web` out of the kit into a private location outside git. Copy the 0.5 release `formalys-web` into the same kit directory and make it executable. Do not copy, edit or delete anything in the state directory.
4. Start with `./formalys-home start`. On first open, the 0.5 binary upgrades schema 4 to schema 5 in one transaction and seeds form history. Records, catalog, keys and the certificate are unchanged.
5. Check with `./formalys-home status`, which must return `{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}` over verified HTTPS. Then sign in with `./formalys-home key` in the separate test profile, open **Designer** for `inventory`, and confirm **Form history** lists the current revision once, with no user.
6. Keep the backup until the Home instance has been checked.

**Rollback.** If step 4 or 5 fails, run `./formalys-home stop`. Copy the backed-up `formalys.db` (and any sidecar files that were in the backup) back into `$FORMALYS_HOME` with mode `0600`, put the 0.4 binary back in the kit, then run `./formalys-home start`. Never start the 0.4 binary on a database that 0.5 has opened unless the backup has been restored first. Rolling back discards anything saved after the backup.

## Open the studio on the Home Server

The server listens only on IPv4 loopback. On the Home Server itself,
`formalys.test` must resolve to `127.0.0.1` for a browser. The launcher does
not edit `/etc/hosts` or any trust store.

Use a **separate test browser profile**. Trust **only** the public CA file
`tls/ca.crt` from the state directory. Do not import `server.key`, the
designer key, or any CA private key. Do not disable certificate checks, and
do not use `curl -k`, `--insecure`, or browser ignore-certificate switches.

After the name resolves and the test profile trusts `ca.crt`, open:

```text
https://formalys.test:18443
```

Sign in with the value printed by `./formalys-home key`.

## Open the studio from another machine over SSH

Keep the Formalys listener on the Home Server loopback. Forward that loopback
port to the client loopback with this exact SSH forwarding:

```bash
ssh -L 127.0.0.1:18443:127.0.0.1:18443 USER@HOME_SERVER
```

On the **client**:

1. Add a hosts entry so `formalys.test` resolves to the client loopback:

   ```text
   127.0.0.1 formalys.test
   ```

2. Copy **only** the public CA certificate from the Home Server state
   directory (`tls/ca.crt`). Do not copy private keys.
3. Create a separate test browser profile and import that public CA into the
   profile trust store only.
4. Open `https://formalys.test:18443` in that profile.

A verified `curl` check from the client, after the tunnel is up, is:

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert ./ca.crt \
  https://formalys.test:18443/api/context
```

The expected JSON is:

```json
{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}
```

## Restart, backup and stop

- After a Home Server restart, run `./formalys-home start`. `init` is not
  required again.
- Stop the server before `backup`. The backup command refuses to copy a live
  database.
- `stop` will not signal a PID unless the process is owned by the current
  user and still matches the recorded start time, `formalys-web` executable
  and database path.

## Limits

- Synthetic data only. Do not load customer records, real credentials or EMU
  databases.
- Loopback only. Do not publish port `18443`, add a tunnel, or bind a public
  interface.
- One home instance per machine, because the origin and port are fixed.
- The CA private key is discarded after signing. `init` will not mint a
  replacement certificate. If the server certificate expires, keep a stopped
  backup and initialize a new `FORMALYS_HOME`.
- No TLS verification bypasses.
