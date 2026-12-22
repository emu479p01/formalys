# Public access recipes (1.0 kits)

[Documentation index](README.md)

This page describes how to reach a Formalys 1.0 instance from places other than
the machine it runs on: through a Cloudflare Tunnel, through a reverse proxy
(Caddy or nginx), or directly on a LAN address. It also covers several instances
on one server and the login limit.

The facts here come from the kit files (`deploy/home`, `deploy/compose`), from
[the instance contract](instance-contract.md) and from the code. Each recipe
says what was tested. **None of the recipes below was run end to end in the
session that wrote this page.** Where a step is only read from the code or the
kit, it is marked *not tested*.

> **Status: DEV sandbox for synthetic data.** Anyone who can reach the sign-in
> page can try to sign in. Put an access layer in front of every public
> hostname (Cloudflare Access, or Tailscale ACLs for a tailnet-only name). Do not
> load real customer data until your own review says so.

## Contents

- [What the 1.0 kits do](#what-the-10-kits-do)
- [Settings that matter](#settings-that-matter)
- [The origin value](#the-origin-value)
- [The listen address](#the-listen-address)
- [Trusted proxies and the client address](#trusted-proxies-and-the-client-address)
- [Recipe A: Cloudflare Tunnel](#recipe-a-cloudflare-tunnel)
- [Recipe B: Reverse proxy (nginx or Caddy)](#recipe-b-reverse-proxy-nginx-or-caddy)
- [Recipe C: Direct HTTPS on a LAN address](#recipe-c-direct-https-on-a-lan-address)
- [Tailscale](#tailscale)
- [Moving the origin](#moving-the-origin)
- [Several instances on one server](#several-instances-on-one-server)
- [Login limit and exposure](#login-limit-and-exposure)
- [Checklist](#checklist)

## What the 1.0 kits do

- Formalys always serves HTTPS. It has its own certificate, issued by the local
  CA that the kit creates in `tls/ca.crt`. There is no plain-HTTP proxy mode in
  1.0: a proxy or tunnel must connect to Formalys over HTTPS and trust that CA.
  *Not tested:* how each proxy is configured to trust the local CA.
- The browser must reach the studio over HTTPS on the origin name, because the
  session cookie is `__Host-formalys` with `Secure`, `HttpOnly` and
  `SameSite=Strict` (`src/auth/cookie.rs`).
- Formalys checks the `Host` header of every request against the stored origin
  exactly (`src/http/app.rs`, `src/http/guard.rs`). Requests that change data
  (any method except GET, HEAD, OPTIONS and TRACE) and any request that carries an
  `Origin` header must also send that exact origin. A mismatch gets `403` with
  code `origin`.
- Forwarding headers are not used to choose the origin. Only the client address
  for the login limit can come from a header, and only from a trusted proxy (see
  [Trusted proxies and the client address](#trusted-proxies-and-the-client-address)).
- The database schema is version 11 (`src/schema/mod.rs`). Choosing or moving
  the origin does not change it.

The 1.0 kits do not have `FORMALYS_MODE`, `serve-proxy` or the 0.30 `tls` and
`proxy` modes. Older notes that use them do not apply.

## Settings that matter

These are the settings in `deploy/home/formalys-home` and
`deploy/compose/compose.yaml`. The Home kit reads them from the environment or
from `init` flags. The Compose kit reads them from `.env`.

| Setting | Meaning |
|---|---|
| `FORMALYS_INSTANCE` | Instance name. Starts with a lowercase letter, then lowercase letters, digits, `_` or `-`, up to 48 characters. Chosen at `init`. |
| `FORMALYS_ENV` | `DEV`, `UAT` or `PROD`. Chosen at `init`. |
| `FORMALYS_ORIGIN` | The HTTPS address users type, for example `https://forms.example.com`. |
| `FORMALYS_LISTEN` | `ADDR:PORT` that Formalys binds to. Optional when the origin has a port of 1024 or more. |
| `FORMALYS_TRUSTED_PROXY` | Address or CIDR range of the proxy that connects to Formalys. Set with the next setting, or not at all. |
| `FORMALYS_CLIENT_ADDRESS_HEADER` | `cf-connecting-ip` or `x-forwarded-for`. |
| `FORMALYS_HOME` (Home kit) | The state directory of one instance. |
| `FORMALYS_OWNER_EMAIL` | Owner email, used at `init`. |
| `TUNNEL_TOKEN`, `FORMALYS_TUNNEL_METRICS_PORT` (Compose kit) | Tunnel token (a secret) and the metrics port of `cloudflared`, default `20241`. |

`FORMALYS_ORIGIN` and `FORMALYS_LISTEN` are stored with the instance at `init`.
Later runs with other values are refused, and a different origin must go through
[Moving the origin](#moving-the-origin).

## The origin value

`FORMALYS_ORIGIN` is `https://HOST` or `https://HOST:PORT` (`src/origin.rs`).

- `HOST` is a lowercase DNS name with at least two labels, at most 253
  characters. Labels use lowercase letters, digits and `-`. Any TLD is accepted,
  for example `forms.example.com`. `formalys.test` is fine for a local install.
- Do not use an IP literal, `localhost`, a trailing dot, uppercase letters, user
  information, a path, a query or a fragment. The last label must not be all
  digits.
- Port `443` is refused. Write the origin without a port instead, for example
  `https://forms.example.com`, because browsers do not send `:443` in `Host`.
- The port, if present, is 1 to 65535 with no sign and no leading zero.

## The listen address

- `FORMALYS_LISTEN` is `ADDR:PORT`. `ADDR` is an IPv4 or IPv6 literal, and the
  port is 1024 or more (`parse_listen` in `src/origin.rs`).
- If `FORMALYS_LISTEN` is empty and the origin has a port of 1024 or more, the
  Home kit listens on `127.0.0.1:<origin port>`. If the origin has no port, the
  kit refuses to start until `FORMALYS_LISTEN` is set.
- The Compose kit uses host networking, so `FORMALYS_LISTEN` is an address of the
  Docker host itself. `127.0.0.1:18443` accepts connections from that machine
  only. The compose file leaves it empty when not set; set it explicitly for any
  public recipe.
- Use a loopback address when the proxy or tunnel runs on the same machine. Do
  not open the listen port to the internet directly.

## Trusted proxies and the client address

Without a trusted proxy, every request that comes through a tunnel or a proxy
carries the proxy's own address. The login limit is then shared by everybody (see
[Login limit and exposure](#login-limit-and-exposure)). To give the server the
real client address, set both values, or neither:

- `FORMALYS_TRUSTED_PROXY`: the address or CIDR range the proxy connects from,
  for example `127.0.0.1/32`. A range that covers every address (`0.0.0.0/0` or
  `::/0`) is refused. Set it to the proxy's own address.
- `FORMALYS_CLIENT_ADDRESS_HEADER`: `cf-connecting-ip` or `x-forwarded-for`.

How the header is read (`docs/instance-contract.md`, "Behind a proxy"):

- The header is read only when the TCP peer is inside the trusted range. From any
  other peer it is ignored.
- `cf-connecting-ip`: exactly one header with one valid address is used.
  Missing, repeated or invalid, the TCP peer is used.
- `x-forwarded-for`: the proxy must replace the header with its own peer address
  (`proxy_set_header X-Forwarded-For $remote_addr;` in nginx). Formalys reads the
  header from the right and takes the first address that is not a trusted proxy.

A wrong value lets visitors pretend to come from another address. Set the header
only in front of a proxy that you control and that replaces the value.

## Recipe A: Cloudflare Tunnel

Cloudflare terminates HTTPS for the public name. `cloudflared` makes an outbound
connection, so no inbound port is opened on the router.

**Status: not tested.** The steps below follow the kit and the contract. The
DNS, tunnel and Access steps happen in the Cloudflare dashboard and were not run.

**1. Start Formalys on loopback with the Cloudflare header.** Home kit:

```bash
export FORMALYS_HOME="$HOME/.local/share/formalys-records"
FORMALYS_INSTANCE=records \
FORMALYS_ENV=PROD \
FORMALYS_ORIGIN=https://forms.example.com \
FORMALYS_LISTEN=127.0.0.1:18443 \
./formalys-home init
FORMALYS_TRUSTED_PROXY=127.0.0.1/32 \
FORMALYS_CLIENT_ADDRESS_HEADER=cf-connecting-ip \
./formalys-home start
```

`init` stores the instance, environment, origin and listen address. The kit's
README sets the trusted-proxy pair on `start` only, so it is not given to
`init`. Choose the environment that matches the data. `PROD` is for real
business data.

Compose kit: set the same values in `.env`, plus `TUNNEL_TOKEN` for step 3.

**2. Point the tunnel at Formalys over HTTPS.** Formalys listens with its own
certificate, so the tunnel's service is `https://127.0.0.1:18443`. The contract
says to give `cloudflared` the name on that certificate (`originServerName`,
here `forms.example.com`) and to keep certificate verification on. The local CA
in `tls/ca.crt` must be trusted by `cloudflared` for that connection. *Not
tested:* how to make `cloudflared` trust that CA. Do not turn verification off.

**3. Run `cloudflared`.** Compose kit, with the tunnel token in `.env`:

```bash
docker compose --profile tunnel up -d --wait
```

The kit pins `cloudflare/cloudflared:2026.12.2`, uses host networking and reads
its ingress rules from the token. The compose file sets no service URL itself,
so the public hostname and its service must be set in the Cloudflare dashboard
(the service in step 2). Without Compose, run `cloudflared` on the host with the
token, for example `TUNNEL_TOKEN=... cloudflared tunnel run`.

**4. Put Cloudflare Access in front of the hostname.** Create a self-hosted Access
application for `forms.example.com` and allow only the people who should sign in.
Without it, the sign-in page is open to anyone with the URL.

**Verify.** *Not run.* Check the public name and the local listener. The local
check uses the kit's CA and sends the public `Host`; it does not disable
certificate checks:

```bash
curl -sS https://forms.example.com/api/context
curl -sS --cacert "$FORMALYS_HOME/tls/ca.crt" \
  --resolve forms.example.com:18443:127.0.0.1 \
  https://forms.example.com:18443/api/context
```

Both must return the instance, environment and origin (`GET /api/context`
returns only those three values). A wrong `Host` must be refused:

```bash
curl -sS -o /dev/null -w '%{http_code}\n' --cacert "$FORMALYS_HOME/tls/ca.crt" \
  --resolve other.example.com:18443:127.0.0.1 \
  https://other.example.com:18443/api/context
```

The last command must print `403`.

## Recipe B: Reverse proxy (nginx or Caddy)

The proxy terminates HTTPS for the public name and connects to Formalys on
loopback over HTTPS. It must send the public `Host` header unchanged.

**Status: not tested.** Neither configuration below was run.

**nginx.** Requirements from the code and the contract:

- `proxy_pass https://127.0.0.1:18443;` and trust for the kit's CA
  (`proxy_ssl_trusted_certificate` with `tls/ca.crt`, and
  `proxy_ssl_verify on`). Do not set `proxy_ssl_verify off`.
- `proxy_set_header Host $host;`. nginx sends its upstream name by default, and
  Formalys refuses any `Host` that is not the origin.
- `proxy_set_header X-Forwarded-For $remote_addr;`, so the header holds only the
  real peer.
- Start Formalys with `FORMALYS_TRUSTED_PROXY=127.0.0.1/32` and
  `FORMALYS_CLIENT_ADDRESS_HEADER=x-forwarded-for`. If nginx runs on another host,
  name that host's address instead.

**Caddy.** Caddy obtains the public certificate for the name. For the upstream,
the same requirements apply: HTTPS to `127.0.0.1:18443`, trust for the kit's CA,
and the public `Host` kept. Caddy's default `reverse_proxy` keeps the `Host`
header of the client. The exact transport directives for the kit's CA were not
checked.

**Verify.** Same as Recipe A: the public name returns the context JSON, and a
wrong `Host` gets `403` on the local listener.

## Recipe C: Direct HTTPS on a LAN address

For users on the same local network, the Home kit can listen on a LAN address.
No proxy is needed, but every device that can route to the address can reach the
sign-in page.

**Status: not tested.** This is the 1.0 form of the older LAN example. The
`FORMALYS_MODE=tls` setting of 0.30 is gone; 1.0 is always HTTPS.

```bash
FORMALYS_INSTANCE=records \
FORMALYS_ENV=DEV \
FORMALYS_ORIGIN=https://forms.lan.example:8443 \
FORMALYS_LISTEN=192.168.1.20:8443 \
./formalys-home init
./formalys-home start
```

- The origin port (8443) and the listen port must match what the users type.
  The listen address must be an address of this machine.
- Each client must resolve `forms.lan.example` to `192.168.1.20` and must trust
  `tls/ca.crt` from the state directory, obtained through a trusted channel.
- Keep certificate verification on for every client. Do not use `curl -k` or a
  browser option that ignores certificate errors.

## Tailscale

The 0.30 Tailscale recipe used `tailscale serve` to forward to a plain-HTTP
proxy listener. That listener does not exist in 1.0, and the 1.0 kits do not
include a Tailscale recipe. Do not copy the 0.30 steps.

*Not documented for 1.0.* If you want to try it, `tailscale serve` must connect
to Formalys over HTTPS and trust the kit's CA, and the tailnet name must be the
origin. This was not tested.

## Moving the origin

The Home kit has a `move-origin NEW` command, and the Compose kit runs it through
its entrypoint. Facts from `deploy/home/formalys-home`:

- It works only on a stopped instance and only when the new origin differs from
  the current one.
- It writes the new origin into the database identity record and the ready
  marker, then stores it in `config`.
- When the origin changes, the launcher refuses a start whose `FORMALYS_ORIGIN`
  differs from the stored origin, and says to use `move-origin`.

*Not tested:* the effect on sessions, the local CA and the browser trust. Make a
backup before the move (`./formalys-home backup`), and check the new origin with
the verify steps above.

Compose kit: stop the service, set `FORMALYS_ORIGIN` in `.env` to the new value,
run `move-origin` in a one-off container, then start the service again:

```bash
docker compose stop formalys
docker compose run --rm --no-deps formalys move-origin https://forms.example.com
docker compose up -d --wait
```

## Several instances on one server

One machine can run more than one instance, for example DEV and PROD. Each
instance has its own name, environment, origin, listen address, state directory,
database, keys and backups. Instances do not share sessions or data.

- `FORMALYS_INSTANCE` and `FORMALYS_ENV` are chosen at `init` and stored. They
  cannot be changed later. Each instance keeps its own state directory
  (`FORMALYS_HOME` for the Home kit).
- Each instance needs its own public name and origin, its own listen port on
  `127.0.0.1` (or another address of the host) and its own tunnel or proxy rule.
- Compose kit: the project and volume are named `formalys-<instance>` by default
  (`FORMALYS_PROJECT` overrides it), so instances do not share a volume. Use one
  copy of the kit folder per instance with its own `.env`. Each copy running
  `cloudflared` needs its own `FORMALYS_TUNNEL_METRICS_PORT`, because each one
  uses host networking.
- Home kit: keep each instance's settings in its own environment (for example one
  file per instance, loaded in its own subshell). *Not tested for 1.0.*
- Give each instance its own Cloudflare Access application, or a tailnet ACL that
  names it. Do not protect only the first hostname.
- Back up and verify each instance with its own settings. A backup from one
  instance does not verify against another.

## Login limit and exposure

Password sign-in is limited per source, and the limit is applied to the pair of
email and client address (`docs/instance-contract.md`):

- A source (an IPv4 address, or an IPv6 /64) has its own progressive delay. A
  locked or delayed source is refused without hashing.
- A correct password from an address that has not failed is not refused because
  of failures from other addresses.
- Password hashing is bounded: one source may have 16 hashes running or queued.
  A full queue answers `busy`. Signed-in people have their own slot for changing a
  password or confirming a link.
- Behind a proxy without `FORMALYS_TRUSTED_PROXY` and the client address header,
  every visitor has the proxy's address. The per-source limit then no longer
  separates visitors. Set the trusted proxy pair.
- Many sources at once can still fill the hashing queue. Add rate limiting at the
  edge (Cloudflare WAF rules, Cloudflare Access, Tailscale ACLs or a rate-limit
  module of the proxy) if you need it.

*Not tested:* the delay values and the `busy` response under load.

## Checklist

- The origin matches the public name exactly and has no port of `443`.
- `FORMALYS_LISTEN` is a loopback address (or the LAN address you intend) on a
  port of 1024 or more.
- The proxy or tunnel connects over HTTPS and trusts the kit's CA. Verification
  stays on.
- The proxy sends the public `Host` unchanged.
- If a proxy is in front, `FORMALYS_TRUSTED_PROXY` and
  `FORMALYS_CLIENT_ADDRESS_HEADER` are both set, and the header is replaced by the
  proxy.
- Cloudflare Access or Tailscale ACLs restrict who can reach each public name.
- `.env` is not committed, and `TUNNEL_TOKEN` is treated as a secret.
- Backups are made with the instance stopped, and each instance has its own.
- Your synthetic-data limits still apply: no customer records and no real
  credentials.
