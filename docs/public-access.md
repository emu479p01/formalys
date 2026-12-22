# Public access recipes (0.30.0)

[Documentation index](README.md)

Formalys serves its studio on one HTTPS origin. By default that origin is
`https://formalys.test:18443`, and the server listens on IPv4 loopback of
the machine it runs on. Only that machine can reach it. This page describes
three ways to reach the same instance from other places, and how to move an
existing instance to a new origin.

> **Written for 0.30.** The 1.0 kits use different settings: there is no
> `FORMALYS_MODE` or `serve-proxy`. For 1.0, see
> [Behind a proxy](instance-contract.md#behind-a-proxy) and the kit guides.
> New recipes are on the [roadmap](../ROADMAP.md#10x-polish).

> **Status: sandbox.** Formalys 0.30.0 is still a DEV sandbox for synthetic
> data. Putting it on a route that other people can reach means anyone who has
> the URL can load the sign-in page. Put an access layer in front of it where
> you can: Cloudflare Access for the tunnel recipe, or Tailscale ACLs for the
> Tailscale recipe. Do not load real customer data. Production hardening,
> rate limits at the edge, monitoring and certificate renewal are out of scope.

## Contents

- [What stays the same](#what-stays-the-same)
- [The origin value](#the-origin-value)
- [The listen address](#the-listen-address)
- [Before you start](#before-you-start)
- [Recipe A: Cloudflare Tunnel](#recipe-a-cloudflare-tunnel)
- [Recipe B: Tailscale Serve](#recipe-b-tailscale-serve)
- [Recipe C: Caddy on the same server](#recipe-c-caddy-on-the-same-server)
- [Direct HTTPS on a LAN address](#direct-https-on-a-lan-address)
- [Moving an existing instance to a new origin](#moving-an-existing-instance-to-a-new-origin)
- [Several instances on one server (0.30.0)](#several-instances-on-one-server-0300)
  - [Worked example](#worked-example)
- [Login limit and exposure](#login-limit-and-exposure)
- [Checklist](#checklist)

## What stays the same

- The web binary (`formalys-web`) checks the `Host` header against the stored
  origin exactly. It also checks the `Origin` header on POST requests and on
  any request that carries one. A mismatch gets `403`.
- `X-Forwarded-*` and other forwarding headers are never trusted. Identity
  and origin come only from the stored configuration and the request's `Host`
  and `Origin`.
- The session cookie is `__Host-formalys` with `Secure`, `HttpOnly` and
  `SameSite=Strict`. The browser must reach the studio over HTTPS, so the
  proxy or tunnel must serve HTTPS to browsers even when Formalys itself
  speaks plain HTTP.
- Web schema stays 10. Moving the origin does not change the database schema.

## The origin value

`ORIGIN` (`FORMALYS_ORIGIN` for the Home kits) is `https://HOST` or
`https://HOST:PORT`.

- `HOST` is a lowercase DNS name with at least two labels. Any TLD is
  accepted, for example `forms.example.com`. `.test` still works for local use.
- Do not use an IP literal, `localhost`, a trailing dot, uppercase letters,
  user information, a path, a query or a fragment.
- The last label must not be all digits.
- Port `443` is refused. Write the origin without a port instead, for example
  `https://forms.example.com`. Browsers never send `:443` in `Host`, so the
  exact match could never succeed with it.
- Ports must be 1 to 65535, without a leading zero.

## The listen address

Proxy mode is started with `serve-proxy`. TLS mode is started with `serve`.

- `serve CERT KEY [--listen ADDR:PORT]` serves HTTPS. `ADDR` may be any IPv4
  or IPv6 literal.
- `serve-proxy [--listen ADDR:PORT]` serves plain HTTP. It is allowed on
  loopback only (`127.0.0.1` or `::1`), so only a proxy on the same host can
  reach it.
- The default listen address is `127.0.0.1:<origin port>`. `--listen` is
  required when the origin has no port, or when its port is below 1024.
- The listen port must be 1024 or higher.

In the Home kits these values are set with `FORMALYS_ORIGIN`,
`FORMALYS_MODE` (`tls` or `proxy`) and `FORMALYS_LISTEN`. See
[deploy/home](../deploy/home/README.md) and
[deploy/compose](../deploy/compose/README.md).

## Before you start

1. Pick the public name, for example `forms.example.com`, and the origin
   `https://forms.example.com`. The name must match what the users type
   exactly, including case.
2. Pick a loopback listen port, for example `127.0.0.1:18080`. Nothing else on
   the host should use it.
3. Decide on the state directory. Mode and listen address are written when the
   Home state is initialized, and so are the instance and environment (0.30).
   This release has no command to change any of them on an existing state. To
   change them, use a new state directory and restore the data with the offline
   backup and recovery commands.

## Recipe A: Cloudflare Tunnel

Cloudflare terminates HTTPS for the public name. `cloudflared` on the
machine makes an outbound connection to Cloudflare, so no inbound port is opened
on the router.

**1. Create the public hostname in the Cloudflare dashboard.**

Zero Trust, Networks, Tunnels: create a tunnel and copy its token. Then add a
public hostname:

| Field | Value |
|---|---|
| Public hostname | `forms.example.com` |
| Service | `http://127.0.0.1:18080` |

**2. Start Formalys in proxy mode.**

Native launcher. If the default state directory already exists, set
`FORMALYS_HOME` to a new directory first:

```bash
FORMALYS_ORIGIN=https://forms.example.com \
FORMALYS_MODE=proxy \
FORMALYS_LISTEN=127.0.0.1:18080 \
./formalys-home init
./formalys-home start
```

Compose kit: set the same three values in `.env`, then start the stack.

**3. Run cloudflared.**

With the Compose kit, put the tunnel token in `.env` and start the optional
profile. The token is a secret. Never commit `.env`.

```bash
docker compose -p formalys-home --profile tunnel up -d --wait
```

The kit pins `cloudflare/cloudflared:2026.12.2` and uses host networking, so
the tunnel reaches `127.0.0.1:18080`.

Without Compose, run `cloudflared` on the host with the token in the
environment, for example `TUNNEL_TOKEN=... cloudflared tunnel run`. Use the
installed `cloudflared` service mode if you want it to start at boot.

**4. Put Cloudflare Access in front of the hostname.**

Create a self-hosted Access application for `forms.example.com` and allow only
the people who should sign in. Without this step the sign-in page is reachable
by anyone with the URL.

**What is checked.** Formalys accepts requests only when `Host` is
`forms.example.com`, and POST requests only when `Origin` is
`https://forms.example.com`. The tunnel forwards the public `Host`. Cloudflare
sends the request over HTTPS, so the `Secure` cookie is returned to the
browser.

**Verify.**

```bash
curl -sS -H 'Host: forms.example.com' http://127.0.0.1:18080/api/context
curl -sS https://forms.example.com/api/context
```

Both must return:

```json
{"env":"DEV","instance":"home","origin":"https://forms.example.com"}
```

A request with a different `Host` header must return `403`. Check this with
`curl -sS -o /dev/null -w '%{http_code}\n' -H 'Host: other.example.com' http://127.0.0.1:18080/api/context`.

## Recipe B: Tailscale Serve

Tailscale Serve publishes the local proxy only to devices in your tailnet. Use
`tailscale serve`, not `tailscale funnel`. Funnel makes the service public on
the internet and is not part of this recipe.

**1. Enable HTTPS for the tailnet** in the Tailscale admin console (MagicDNS
and HTTPS certificates). Note the machine name: `<machine>.<tailnet>.ts.net`.

**2. Start Formalys in proxy mode.** The origin has no port, so `FORMALYS_LISTEN`
is required.

```bash
FORMALYS_ORIGIN=https://<machine>.<tailnet>.ts.net \
FORMALYS_MODE=proxy \
FORMALYS_LISTEN=127.0.0.1:18080 \
./formalys-home init
./formalys-home start
```

**3. Publish the listener on the tailnet.**

```bash
tailscale serve --bg --https=443 http://127.0.0.1:18080
tailscale serve status
```

Use `tailscale serve reset` to remove the published listener.

**What is checked.** The same `Host` and `Origin` rules as in Recipe A, with
`<machine>.<tailnet>.ts.net` as the expected name. Access is limited by the
tailnet, and ACLs can restrict it further to named users or devices.

**Verify.** From the server, check the local listener with the tailnet name
as `Host`:

```bash
curl -sS -H 'Host: <machine>.<tailnet>.ts.net' http://127.0.0.1:18080/api/context
```

From another tailnet device, check the published name:

```bash
curl -sS https://<machine>.<tailnet>.ts.net/api/context
```

If the second check is refused, first confirm the `Host` value that Tailscale
sends to the local listener, then compare it with the stored origin. Do not add
forwarded-host headers to work around it, because Formalys ignores them.

## Recipe C: Caddy on the same server

Caddy terminates HTTPS for the public name and obtains the certificate itself.
The public name must resolve to the server, and ports 80 and 443 must
reach Caddy for the certificate challenge.

**1. Start Formalys in proxy mode.**

```bash
FORMALYS_ORIGIN=https://forms.example.com \
FORMALYS_MODE=proxy \
FORMALYS_LISTEN=127.0.0.1:18080 \
./formalys-home init
./formalys-home start
```

**2. Write the Caddyfile.**

```text
forms.example.com {
	reverse_proxy 127.0.0.1:18080
}
```

Keep the default `Host` header. Do not add `header_up Host`. Caddy passes the
original host name to the upstream by default, and Formalys needs it to match
the stored origin.

**3. Validate and reload Caddy.**

```bash
caddy validate --config /etc/caddy/Caddyfile
sudo systemctl reload caddy
```

**What is checked.** The same `Host` and `Origin` rules as in Recipe A. Caddy
adds forwarding headers, and Formalys ignores them. Caddy does not add
authentication. Add an access layer, such as a Caddy `basic_auth` or an identity
proxy, if you need one in front of the sign-in page.

**Verify.**

```bash
curl -sS -H 'Host: forms.example.com' http://127.0.0.1:18080/api/context
curl -sS https://forms.example.com/api/context
```

The second command must return the same JSON as in Recipe A.

## Direct HTTPS on a LAN address

For users on the same local network, the Home launcher can serve HTTPS on a
LAN address in TLS mode. This needs no proxy, but the listener is reachable by
every device that can route to it.

```bash
FORMALYS_ORIGIN=https://forms.lan.example:8443 \
FORMALYS_MODE=tls \
FORMALYS_LISTEN=192.168.1.20:8443 \
./formalys-home init
./formalys-home start
```

- The origin port is 8443, and the listen address is the LAN address, so the
  launcher passes `--listen` to `serve`.
- The certificate is issued by the local CA in `tls/ca.crt` for the origin
  name only. Make the name resolve to the LAN address, and install only
  `tls/ca.crt` in the browser profile that tests the studio.
- Certificate verification must stay on for every client. Do not use
  `curl -k` or a browser option that ignores certificate errors.

The same `serve --listen` option is available in the web binary for other
deployments. Use it only with a certificate that clients already trust.

## Moving an existing instance to a new origin

Use `move-origin` when the public name changes, for example from the test
name to `forms.example.com`. It only changes the stored origin of a stopped
instance.

What it does:

- Rebinds the database identity to the new origin.
- Revokes every active session, so everyone signs in again.
- Leaves every access key valid. Users sign in with their existing keys.
- Keeps the mode and listen address unchanged.
- In TLS mode, when the host name changes, regenerates the local CA and
  certificate. Reinstall the new `tls/ca.crt` on every client.
- Does not change the database schema.

A backup taken before the move still carries the old origin. `verify-backup`
and `recover` still accept it (instance and environment must match) and print a
note. A recovered copy keeps the old origin: run `formalys-web origin-move` on
that copy before serving it.

**Native launcher.**

```bash
./formalys-home stop
./formalys-home status
./formalys-home backup
# FORMALYS_ORIGIN may be unset, the current origin or the new origin.
./formalys-home move-origin https://forms.example.com
./formalys-home start
./formalys-home status
```

The launcher refuses `move-origin` while the server is running. During the
move, `FORMALYS_ORIGIN` may hold either the current or the new origin. The new
config is staged as `config.new` and replaces `config` only after the database
has moved.

**Compose kit.** The container's environment always carries `FORMALYS_ORIGIN`
from `.env`. Edit `.env` before or after the move; it must hold the new origin
before the next `up`.

```bash
docker compose -p formalys-home stop formalys
# Edit .env: FORMALYS_ORIGIN=https://forms.example.com (before or after the move)
docker compose -p formalys-home run --rm --no-deps formalys move-origin https://forms.example.com
docker compose -p formalys-home up -d --wait
```

If `.env` still holds the old origin at `up`, the start is refused because the
stored origin and the environment differ. Correct `.env` and retry.

The web binary has the same operation for a stopped database. Its arguments
are `origin-move DB INSTANCE ENV CURRENT_ORIGIN NEW_ORIGIN`. The binary does
not check for a running server; the launcher and the Compose entrypoint do.

## Several instances on one server (0.30.0)

One machine can run more than one Formalys instance, for example DEV, UAT and
PROD. Each instance has its own origin, listen port, state directory, database,
keys, backups and, if you publish it, its own tunnel or ingress rule. Instances
do not share sessions or data.

Two settings are chosen at `init` and stored in the state's `config` file:

- `FORMALYS_INSTANCE` is the instance name: 1 to 48 characters, first `a` to
  `z`, then `a` to `z`, `0` to `9`, `_` or `-`. The default is `home`.
- `FORMALYS_ENV` is `DEV`, `UAT` or `PROD`. The default is `DEV`.

Neither can be changed after init, and there is no command to move an
instance to another name or environment. Later commands with a different value
stop with an error. Re-running `init` without `FORMALYS_INSTANCE` keeps the
stored instance. Choose both before the first start.

### Worked example

| Instance | Environment | Origin | Listen address | Default state directory (native) |
|---|---|---|---|---|
| `dev` | `DEV` | `https://dev.forms.example.com` | `127.0.0.1:18081` | `$HOME/.local/share/formalys-dev` |
| `uat` | `UAT` | `https://uat.forms.example.com` | `127.0.0.1:18082` | `$HOME/.local/share/formalys-uat` |
| `prod` | `PROD` | `https://forms.example.com` | `127.0.0.1:18083` | `$HOME/.local/share/formalys-prod` |

Each instance runs in proxy mode. Each hostname points at its own listen port
through its own tunnel or ingress rule.

**Native launcher.** One kit folder can serve all three instances, because
each instance keeps its state in its own directory. Every command for an
instance other than `home` needs that instance's `FORMALYS_INSTANCE` (or
`FORMALYS_HOME`). Without it, the launcher reads the `home` state directory. One
simple way is an env file per instance, which stays out of git:

```bash
# dev.env
export FORMALYS_INSTANCE=dev
export FORMALYS_ENV=DEV
export FORMALYS_ORIGIN=https://dev.forms.example.com
export FORMALYS_MODE=proxy
export FORMALYS_LISTEN=127.0.0.1:18081
```

Load each file in its own subshell, so values do not leak between instances:

```bash
cd /path/to/kit
(. ./dev.env && ./formalys-home init && ./formalys-home start && ./formalys-home status)
(. ./uat.env && ./formalys-home init && ./formalys-home start && ./formalys-home status)
(. ./prod.env && ./formalys-home init && ./formalys-home start && ./formalys-home status)
```

Later commands (`stop`, `backup`, `status`) use the same subshell pattern.

**Compose kit.** Use one copy of the kit folder per instance, each with its own
`.env`. The Compose project, and with it the `state` volume, defaults to
`formalys-<FORMALYS_INSTANCE>`, so different instance names never share a
project. Set `FORMALYS_PROJECT` only to override that name. Each copy that runs
its own tunnel needs its own `FORMALYS_TUNNEL_METRICS_PORT` (default `20241`),
because every `cloudflared` uses the host network.

```dotenv
# formalys-compose-dev/.env   (project: formalys-dev)
FORMALYS_INSTANCE=dev
FORMALYS_ENV=DEV
FORMALYS_ORIGIN=https://dev.forms.example.com
FORMALYS_MODE=proxy
FORMALYS_LISTEN=127.0.0.1:18081
TUNNEL_TOKEN=<token of the dev tunnel>
FORMALYS_TUNNEL_METRICS_PORT=20241
```

Start it from inside that copy:

```bash
cd formalys-compose-dev
docker compose up -d --build --wait
```

Compose reads the project name from `.env`, so `-p` is not needed. If you
pass `-p`, it must equal `formalys-<instance>` (or your `FORMALYS_PROJECT`).
`-p formalys-home` is correct for the default instance `home`.

Keep `FORMALYS_INSTANCE` and `FORMALYS_ENV` in every `.env`. Compose always
passes them to the container. A `.env` without them falls back to `home` and
`DEV`, and the start is refused for an instance stored under another name.

The Compose kits use host networking, so each copy needs its own
`FORMALYS_LISTEN` port.

**Tunnel options.** Choose one of these.

- **One tunnel per instance.** Create one Cloudflare Tunnel per instance, and
  give each kit copy its own `TUNNEL_TOKEN`. Start each copy with
  `docker compose --profile tunnel up -d --wait`. Each public hostname points at
  its own listen address, for example `http://127.0.0.1:18081`. Native: run
  `TUNNEL_TOKEN=... cloudflared tunnel run` once per instance.
- **One `cloudflared` with several ingress rules.** Create one tunnel, add a DNS
  route for each hostname (`cloudflared tunnel route dns <tunnel> <hostname>`),
  and run a single `cloudflared` on the machine. Kit copies then do not use
  `--profile tunnel`. A locally managed tunnel reads its rules from a config
  file such as this one:

  ```yaml
  # /etc/cloudflared/config.yml
  tunnel: <TUNNEL-UUID>
  credentials-file: /etc/cloudflared/<TUNNEL-UUID>.json

  ingress:
    - hostname: dev.forms.example.com
      service: http://127.0.0.1:18081
    - hostname: uat.forms.example.com
      service: http://127.0.0.1:18082
    - hostname: forms.example.com
      service: http://127.0.0.1:18083
    - service: http_status:404
  ```

  Run it with `cloudflared tunnel --config /etc/cloudflared/config.yml run`.
  The last rule must be the catch-all. A tunnel started with a token takes its
  rules from the Cloudflare dashboard instead, so the file does not apply there.

Whichever option you choose, put Cloudflare Access on each hostname, not only
on the first one.

**Verify each instance.** Check the public name of each instance. Each must
return its own instance and environment:

```bash
curl -sS https://dev.forms.example.com/api/context
curl -sS https://uat.forms.example.com/api/context
curl -sS https://forms.example.com/api/context
```

For example, the DEV check returns
`{"env":"DEV","instance":"dev","origin":"https://dev.forms.example.com"}`.

Check the local listener of one instance with its own `Host`, and a `Host`
that belongs to another instance. The second request must return `403`:

```bash
curl -sS -H 'Host: uat.forms.example.com' http://127.0.0.1:18082/api/context
curl -sS -o /dev/null -w '%{http_code}\n' -H 'Host: uat.forms.example.com' http://127.0.0.1:18081/api/context
```

Native: `(. ./dev.env && ./formalys-home status)`. Compose: `docker compose ps`
must show the service as healthy in that copy.

**What each environment allows.** `FORMALYS_ENV` sets which rules apply to an
instance. It does not change how the instance is reached. In `DEV` people with
Designer rights change tables, forms, scripts and reports. In `UAT` and `PROD`
the Designer cannot edit them. They arrive as a package made in `DEV`.

**Checklist for each instance.**

- A public name that no other instance uses. Its origin matches that name exactly.
- A listen port on `127.0.0.1` that no other instance uses. If the port is
  busy, `start` stops with the message "another instance may use it".
- Its own state directory. Two instances must never share a state directory or
  a Compose project. `init` refuses a state directory that belongs to another
  instance when `FORMALYS_INSTANCE` names a different one.
- Its own designer key. Each instance creates its key at `init`. Keep the key
  file in that instance's state, and do not copy key files between instances.
- Its own backups. Run `backup` for each instance, and run `verify-backup` and
  `recover` with that instance's settings. A backup from one instance does not
  verify against another.
- Its own tunnel token or ingress rule, and its own Cloudflare Access
  application.
- The environment chosen at `init`, recorded before the first start.

## Login limit and exposure

The login endpoint allows 20 failed attempts per minute for the whole
instance. Behind a proxy the server cannot tell clients apart (it never trusts
`X-Forwarded-*`), so the limit is global. From 0.29 a correct key always signs
in, even while the limit is reached; only wrong keys get `429`. Keys are random
256-bit values, so the limit is not what protects them. Add rate limiting at
the edge (Cloudflare WAF rules, Cloudflare Access, Tailscale ACLs or a Caddy
rate-limit module) if you need to slow down noisy clients.

`serve-proxy` closes a connection that has not sent a complete first request
within 10 seconds, the same as `serve`.

## Checklist

- The public origin has no port when it is served on 443, and it matches the
  name users type.
- `FORMALYS_MODE=proxy` and `FORMALYS_LISTEN` is a loopback address on a port
  of 1024 or higher.
- The proxy forwards `Host` unchanged, and the browser sees HTTPS.
- Cloudflare Access or Tailscale ACLs restrict who can reach the name.
- `.env` holds no real secret in git, and `TUNNEL_TOKEN` is a secret.
- Your synthetic-data limits still apply: no customer records and no real
  credentials.
