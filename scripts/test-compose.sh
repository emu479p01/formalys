#!/usr/bin/env bash
# Isolated Docker Compose acceptance check of an extracted Compose Home kit.
#
# Verifies the adjacent SHA-256 file, extracts ARCHIVE into a fresh temporary
# directory, and always runs static kit checks. If Docker Compose is available,
# `docker compose config` is also checked. When a local rootful engine is
# present, a uniquely named Compose project is started. The service stays on
# 127.0.0.1:18443. Health, TLS, login, record persistence, restart and stopped
# backup are checked with the kit CA. The designer key is captured to a private
# file and never printed. Certificate verification is never disabled.
#
# If 127.0.0.1:18443 is occupied, or the Docker engine is remote or rootless,
# the live checks refuse to run and do not touch the listener or foreign
# resources. Cleanup removes only this project's containers, network, volume
# and locally built image. Without a Docker engine, the script stops after the
# static and staged checks.
#
# Usage: scripts/test-compose.sh ARCHIVE
set -euo pipefail
export LC_ALL=C

usage() {
  echo "usage: $0 ARCHIVE" >&2
  exit 2
}

die() {
  echo "test-compose: $*" >&2
  exit 1
}

pass() {
  echo "PASS $*"
}

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
repo_license="$repo/LICENSE"
[[ -f $repo_license ]] || die "missing repository LICENSE"

[[ $# -eq 1 ]] || usage
archive_arg=$1
[[ -f $archive_arg && ! -L $archive_arg ]] || die "ARCHIVE not found"
archive_dir=$(cd -- "$(dirname -- "$archive_arg")" && pwd)
base=$(basename -- "$archive_arg")
[[ $base =~ ^(formalys-compose-[0-9]+\.[0-9]+\.[0-9]+-linux-x86_64(-test)?)\.tar\.gz$ ]] \
  || die "ARCHIVE must be named formalys-compose-X.Y.Z-linux-x86_64[-test].tar.gz"
name=${BASH_REMATCH[1]}
[[ -f "$archive_dir/$base.sha256" && ! -L "$archive_dir/$base.sha256" ]] \
  || die "missing adjacent $base.sha256"
(cd -- "$archive_dir" && sha256sum -c --quiet -- "$base.sha256") \
  || die "checksum does not match the archive"
pass "archive checksum"

ORIGIN_HOST=formalys.test
PORT=18443
ORIGIN="https://${ORIGIN_HOST}:${PORT}"
RESOLVE="${ORIGIN_HOST}:${PORT}:127.0.0.1"

umask 077
work=$(mktemp -d)
[[ -n $work && -d $work ]] || die "could not create a temporary directory"
chmod 700 "$work"

project="fctest$(python3 -I -c 'import secrets; print(secrets.token_hex(8))')"
[[ $project =~ ^[a-z0-9][a-z0-9_-]*$ ]] || die "could not allocate a project name"

started=0
pkg=""
ca_file=""
stage_pid=""
two_dev_pid=""
two_prod_pid=""
cleanup() {
  local rc=$?
  if [[ -n ${stage_pid:-} ]]; then
    kill "$stage_pid" >/dev/null 2>&1 || true
    wait "$stage_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n ${two_dev_pid:-} ]]; then
    kill "$two_dev_pid" >/dev/null 2>&1 || true
    wait "$two_dev_pid" >/dev/null 2>&1 || true
  fi
  if [[ -n ${two_prod_pid:-} ]]; then
    kill "$two_prod_pid" >/dev/null 2>&1 || true
    wait "$two_prod_pid" >/dev/null 2>&1 || true
  fi
  if (( started )) && [[ -n $pkg && -f $pkg/compose.yaml ]]; then
    compose down -v --remove-orphans --rmi local >/dev/null 2>&1 || true
  fi
  if [[ -n ${work:-} && -d $work ]]; then
    rm -rf -- "$work"
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

: > "$work/cookies.txt"
chmod 600 "$work/cookies.txt"

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

port_busy() {
  (exec 3<>"/dev/tcp/127.0.0.1/$PORT") >/dev/null 2>&1
}

compose() {
  docker compose -p "$project" --project-directory "$pkg" -f "$pkg/compose.yaml" "$@"
}

# ---- host, engine and port guards -----------------------------------------

[[ $(uname -s) == Linux ]] || die "this check supports Linux only"
[[ $(uname -m) == x86_64 ]] || die "this check supports Linux x86-64 only"
need_cmd curl
need_cmd python3
need_cmd tar
need_cmd sha256sum
need_cmd gzip

# ---- safe extraction ------------------------------------------------------

python3 -I - "$archive_dir/$base" "$name" <<'PY' || die "archive members are not a safe Compose kit"
import sys, tarfile

import re

archive, name = sys.argv[1], sys.argv[2]
keys = 0
allowed = {
    name,
    f"{name}/",
    f"{name}/compose.yaml",
    f"{name}/Dockerfile",
    f"{name}/.dockerignore",
    f"{name}/.env.example",
    f"{name}/entrypoint.sh",
    f"{name}/formalys-home",
    f"{name}/formalys-web",
    f"{name}/formalys-runner.py",
    f"{name}/build-info.json",
    f"{name}/LICENSE",
    f"{name}/README.md",
}
required = {
    f"{name}/compose.yaml",
    f"{name}/Dockerfile",
    f"{name}/.dockerignore",
    f"{name}/.env.example",
    f"{name}/entrypoint.sh",
    f"{name}/formalys-home",
    f"{name}/formalys-web",
    f"{name}/formalys-runner.py",
    f"{name}/build-info.json",
    f"{name}/LICENSE",
    f"{name}/README.md",
}
seen = set()
with tarfile.open(archive, "r:gz") as tf:
    members = tf.getmembers()
    if not members:
        sys.exit(1)
    for m in members:
        path = m.name
        if path.startswith("/") or path.startswith("\\"):
            sys.exit(1)
        parts = path.split("/")
        if any(p in ("", ".", "..") for p in parts[:-1]) or (parts and parts[-1] in (".", "..")):
            sys.exit(1)
        key = re.fullmatch(re.escape(name) + r"/release-keys/[0-9a-f]{16}\.pem", path)
        if path.rstrip("/") == f"{name}/release-keys":
            if not m.isdir():
                sys.exit(1)
            continue
        if key:
            keys += 1
        elif path not in allowed and path.rstrip("/") not in allowed:
            sys.exit(1)
        if m.issym() or m.islnk() or m.isfifo() or m.ischr() or m.isblk() or m.isdev():
            sys.exit(1)
        if m.isdir():
            if path.rstrip("/") != name:
                sys.exit(1)
            continue
        if not m.isreg():
            sys.exit(1)
        if not key:
            seen.add(path)
if seen != required or keys < 1:
    sys.exit(1)
PY

mkdir -- "$work/extract"
tar --no-same-owner -xzf "$archive_dir/$base" -C "$work/extract"
pkg="$work/extract/$name"
[[ -d $pkg && ! -L $pkg ]] || die "extracted package directory is missing"
for f in compose.yaml Dockerfile .dockerignore .env.example entrypoint.sh formalys-home formalys-web formalys-runner.py build-info.json LICENSE README.md; do
  [[ -f $pkg/$f && ! -L $pkg/$f ]] || die "extracted package is missing an expected file"
done
extra=$(find "$pkg" -mindepth 1 -maxdepth 1 ! -name compose.yaml ! -name Dockerfile \
  ! -name .dockerignore ! -name .env.example ! -name entrypoint.sh ! -name formalys-home \
  ! -name formalys-web ! -name formalys-runner.py ! -name build-info.json \
  ! -name release-keys ! -name LICENSE ! -name README.md | wc -l)
[[ $extra -eq 0 ]] || die "extracted package contains an unexpected file"
cmp --silent "$pkg/LICENSE" "$repo_license" \
  || die "package LICENSE does not match repository LICENSE"
[[ -x $pkg/entrypoint.sh && -x $pkg/formalys-home && -x $pkg/formalys-web ]] \
  || die "extracted package is missing an executable file"
grep -Eq '^[[:space:]]*network_mode:[[:space:]]*host[[:space:]]*$' "$pkg/compose.yaml" \
  || die "compose.yaml does not use host networking"
grep -Eq 'FORMALYS_ORIGIN' "$pkg/compose.yaml" || die "compose.yaml does not pass FORMALYS_ORIGIN"
grep -Eq 'FORMALYS_MODE' "$pkg/compose.yaml" || die "compose.yaml does not pass FORMALYS_MODE"
grep -Eq 'FORMALYS_LISTEN' "$pkg/compose.yaml" || die "compose.yaml does not pass FORMALYS_LISTEN"
grep -Eq 'FORMALYS_INSTANCE' "$pkg/compose.yaml" || die "compose.yaml does not pass FORMALYS_INSTANCE"
grep -Eq 'FORMALYS_ENV' "$pkg/compose.yaml" || die "compose.yaml does not pass FORMALYS_ENV"
grep -Fxq 'name: ${FORMALYS_PROJECT:-formalys-${FORMALYS_INSTANCE:-home}}' "$pkg/compose.yaml" \
  || die "compose.yaml project name must default to formalys-<instance>"
grep -Eq '^FORMALYS_PROJECT=' "$pkg/.env.example" \
  && die ".env.example must leave FORMALYS_PROJECT commented out"
grep -Eq 'profiles:[[:space:]]*\["tunnel"\]' "$pkg/compose.yaml" \
  || die "compose.yaml is missing the tunnel profile"
grep -Eq 'cloudflare/cloudflared:[0-9]{4}\.[0-9]+\.[0-9]+' "$pkg/compose.yaml" \
  || die "cloudflared image is not pinned by tag"
grep -Fq '"tunnel", "--no-autoupdate", "--metrics", "127.0.0.1:${FORMALYS_TUNNEL_METRICS_PORT:-20241}", "run"' "$pkg/compose.yaml" \
  || die "cloudflared command must keep metrics on loopback"
grep -Eq 'TUNNEL_TOKEN' "$pkg/compose.yaml" || die "compose.yaml does not pass TUNNEL_TOKEN"
grep -Eq 'cap_drop:' "$pkg/compose.yaml" || die "compose.yaml does not drop capabilities"
grep -Eq 'no-new-privileges:true' "$pkg/compose.yaml" \
  || die "compose.yaml does not set no-new-privileges"
grep -Fq 'test: ["CMD", "/opt/formalys/entrypoint.sh", "health"]' "$pkg/compose.yaml" \
  || die "healthcheck must run entrypoint.sh health"
grep -qx '# FORMALYS_PROJECT=formalys-home' "$pkg/.env.example" \
  || die ".env.example is missing the commented project override"
grep -qx 'FORMALYS_TUNNEL_METRICS_PORT=20241' "$pkg/.env.example" \
  || die ".env.example is missing the tunnel metrics port"
grep -qx 'FORMALYS_INSTANCE=home' "$pkg/.env.example" \
  || die ".env.example is missing the default instance placeholder"
grep -qx 'FORMALYS_ENV=DEV' "$pkg/.env.example" \
  || die ".env.example is missing the default env placeholder"
grep -qx 'FORMALYS_ORIGIN=https://formalys.test:18443' "$pkg/.env.example" \
  || die ".env.example is missing the default origin placeholder"
grep -qx 'FORMALYS_MODE=tls' "$pkg/.env.example" \
  || die ".env.example is missing the default mode placeholder"
grep -qx 'FORMALYS_LISTEN=127.0.0.1:18443' "$pkg/.env.example" \
  || die ".env.example is missing the default listen placeholder"
grep -qx 'TUNNEL_TOKEN=replace-with-cloudflare-tunnel-token' "$pkg/.env.example" \
  || die ".env.example is missing the tunnel token placeholder"
if grep -Eq 'TUNNEL_TOKEN=eyJ|TUNNEL_TOKEN=[A-Za-z0-9_-]{40,}' "$pkg/.env.example"; then
  die ".env.example must not contain a real tunnel token"
fi
[[ ! -e $pkg/.env ]] || die "extracted package must not contain a real .env file"
grep -Eq '127\.0\.0\.1:18443|formalys\.test:18443' "$pkg/.env.example" "$pkg/entrypoint.sh" \
  >/dev/null || die "kit does not keep the loopback origin"
pass "extracted package layout"

# ---- staged entrypoint run (no Docker) -----------------------------------
# Runs the kit's entrypoint from a copy in proxy mode and checks that the
# same `health` command the Compose healthcheck uses passes and fails.
stage_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
stage="$work/stage"
mkdir -p "$stage/kit" "$stage/data"
cp -R "$pkg/entrypoint.sh" "$pkg/formalys-home" "$pkg/formalys-web" "$pkg/formalys-runner.py" "$pkg/build-info.json" "$pkg/release-keys" "$stage/kit/"
stage_usage=$("$stage/kit/formalys-web" 2>&1 || true)
if [[ $stage_usage == *serve-proxy* ]]; then
  (
    export FORMALYS_HOME="$stage/data/home"
    export FORMALYS_ORIGIN="https://forms.example.com"
    export FORMALYS_MODE=proxy
    export FORMALYS_LISTEN="127.0.0.1:${stage_port}"
    exec "$stage/kit/entrypoint.sh" serve
  ) >"$stage/serve.log" 2>&1 &
  stage_pid=$!
  stage_ok=0
  for ((i = 0; i < 40; i++)); do
    if FORMALYS_HOME="$stage/data/home" "$stage/kit/entrypoint.sh" health >/dev/null 2>&1; then
      stage_ok=1
      break
    fi
    sleep 0.25
  done
  kill "$stage_pid" 2>/dev/null || true
  wait "$stage_pid" 2>/dev/null || true
  stage_pid=""
  [[ $stage_ok == 1 ]] || die "staged entrypoint health did not pass in proxy mode"
  pass "staged entrypoint health in proxy mode"
  [[ -f $stage/data/home/current.json ]] || die "staged serve did not go through the update runner"
  pass "staged serve recorded the bundled release"
  if FORMALYS_HOME="$stage/data/home" "$stage/kit/entrypoint.sh" health >/dev/null 2>&1; then
    die "staged entrypoint health passed with the server stopped"
  fi
  pass "staged entrypoint health fails when stopped"

  # Two instances side by side: DEV proxy and PROD proxy, different ports
  # and origins, both healthy at once, identities correct, backups separate.
  two_dev_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
  two_prod_port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
  [[ $two_dev_port != "$two_prod_port" ]] || die "could not allocate two staged ports"
  two="$work/two"
  mkdir -p "$two/dev-kit" "$two/prod-kit" "$two/dev-data" "$two/prod-data"
  cp -R "$pkg/entrypoint.sh" "$pkg/formalys-home" "$pkg/formalys-web" "$pkg/formalys-runner.py" "$pkg/build-info.json" "$pkg/release-keys" "$two/dev-kit/"
  cp -R "$pkg/entrypoint.sh" "$pkg/formalys-home" "$pkg/formalys-web" "$pkg/formalys-runner.py" "$pkg/build-info.json" "$pkg/release-keys" "$two/prod-kit/"
  (
    export FORMALYS_HOME="$two/dev-data/home"
    export FORMALYS_INSTANCE=dev
    export FORMALYS_ENV=DEV
    export FORMALYS_ORIGIN="https://dev.example.com"
    export FORMALYS_MODE=proxy
    export FORMALYS_LISTEN="127.0.0.1:${two_dev_port}"
    exec "$two/dev-kit/entrypoint.sh" serve
  ) >"$two/dev-serve.log" 2>&1 &
  two_dev_pid=$!
  (
    export FORMALYS_HOME="$two/prod-data/home"
    export FORMALYS_INSTANCE=prod
    export FORMALYS_ENV=PROD
    export FORMALYS_ORIGIN="https://prod.example.com"
    export FORMALYS_MODE=proxy
    export FORMALYS_LISTEN="127.0.0.1:${two_prod_port}"
    exec "$two/prod-kit/entrypoint.sh" serve
  ) >"$two/prod-serve.log" 2>&1 &
  two_prod_pid=$!
  two_dev_ok=0
  two_prod_ok=0
  for ((i = 0; i < 40; i++)); do
    if FORMALYS_HOME="$two/dev-data/home" "$two/dev-kit/entrypoint.sh" health >/dev/null 2>&1; then
      two_dev_ok=1
    fi
    if FORMALYS_HOME="$two/prod-data/home" "$two/prod-kit/entrypoint.sh" health >/dev/null 2>&1; then
      two_prod_ok=1
    fi
    if [[ $two_dev_ok == 1 && $two_prod_ok == 1 ]]; then
      break
    fi
    sleep 0.25
  done
  [[ $two_dev_ok == 1 && $two_prod_ok == 1 ]] || {
    kill "$two_dev_pid" "$two_prod_pid" 2>/dev/null || true
    wait "$two_dev_pid" 2>/dev/null || true
    wait "$two_prod_pid" 2>/dev/null || true
    die "staged two-instance health did not pass while both were running"
  }
  code=$(curl --noproxy '*' --silent --max-time 5 -o "$work/resp.json" -w '%{http_code}' \
    -H "Host: dev.example.com" \
    "http://127.0.0.1:${two_dev_port}/api/context") || die "staged DEV context request failed"
  [[ $code == 200 ]] || die "staged DEV GET /api/context returned $code"
  python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1], encoding="utf-8"))
sys.exit(0 if d.get("origin")=="https://dev.example.com" and d.get("env")=="DEV" and d.get("instance")=="dev" else 1)' \
    "$work/resp.json" || die "staged DEV context identity mismatch"
  code=$(curl --noproxy '*' --silent --max-time 5 -o "$work/resp.json" -w '%{http_code}' \
    -H "Host: prod.example.com" \
    "http://127.0.0.1:${two_prod_port}/api/context") || die "staged PROD context request failed"
  [[ $code == 200 ]] || die "staged PROD GET /api/context returned $code"
  python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1], encoding="utf-8"))
sys.exit(0 if d.get("origin")=="https://prod.example.com" and d.get("env")=="PROD" and d.get("instance")=="prod" else 1)' \
    "$work/resp.json" || die "staged PROD context identity mismatch"
  grep -qx 'instance=dev' "$two/dev-data/home/config" || die "staged DEV config instance mismatch"
  grep -qx 'env=DEV' "$two/dev-data/home/config" || die "staged DEV config env mismatch"
  grep -qx 'instance=prod' "$two/prod-data/home/config" || die "staged PROD config instance mismatch"
  grep -qx 'env=PROD' "$two/prod-data/home/config" || die "staged PROD config env mismatch"
  pass "staged two instances healthy at once with correct identities"
  kill "$two_dev_pid" "$two_prod_pid" 2>/dev/null || true
  wait "$two_dev_pid" 2>/dev/null || true
  wait "$two_prod_pid" 2>/dev/null || true
  two_dev_pid=""
  two_prod_pid=""
  FORMALYS_HOME="$two/dev-data/home" "$two/dev-kit/entrypoint.sh" backup >/dev/null \
    || die "staged DEV backup failed"
  FORMALYS_HOME="$two/prod-data/home" "$two/prod-kit/entrypoint.sh" backup >/dev/null \
    || die "staged PROD backup failed"
  [[ -d $two/dev-data/home/backups && -d $two/prod-data/home/backups ]] \
    || die "staged backups were not written"
  [[ $two/dev-data/home/backups != "$two/prod-data/home/backups" ]] \
    || die "staged instances shared a backup directory"
  pass "staged two-instance backups stay separate"
else
  echo "SKIP staged entrypoint run: formalys-web serve-proxy is unsupported"
fi

if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
  docker compose -f "$pkg/compose.yaml" --project-directory "$pkg" config >/dev/null \
    || die "docker compose config failed"
  docker compose -f "$pkg/compose.yaml" --project-directory "$pkg" --profile tunnel config >/dev/null \
    || die "docker compose --profile tunnel config failed"
  pass "docker compose config"
else
  echo "SKIP docker compose config: Docker Compose is unavailable"
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "SKIP live Compose checks: Docker Engine is not installed"
  echo "PASS compose package static test: $name"
  exit 0
fi

if [[ -n ${DOCKER_HOST:-} && ${DOCKER_HOST} != unix://* ]]; then
  die "refusing remote Docker engine"
fi
if [[ -n ${DOCKER_CONTEXT:-} ]]; then
  ctx_host=$(docker context inspect "$DOCKER_CONTEXT" --format '{{.Endpoints.docker.Host}}' 2>/dev/null) \
    || die "could not inspect Docker context"
  [[ $ctx_host == unix://* ]] || die "refusing remote Docker engine"
fi
engine_host=$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null) \
  || die "could not inspect the local Docker engine"
[[ $engine_host == unix://* ]] || die "refusing remote Docker engine"
docker info >/dev/null 2>&1 || die "local Docker engine is unavailable"
sec_opts=$(docker info --format '{{json .SecurityOptions}}' 2>/dev/null) || die "docker info failed"
[[ $sec_opts != *rootless* ]] || die "refusing rootless Docker engine"
ostype=$(docker info --format '{{.OSType}}' 2>/dev/null) || die "docker info failed"
[[ $ostype == linux ]] || die "refusing non-Linux Docker engine"
arch=$(docker info --format '{{.Architecture}}' 2>/dev/null) || true
if [[ -n $arch && $arch != x86_64 && $arch != amd64 ]]; then
  die "refusing non-amd64 Docker engine"
fi
pass "local rootful Docker engine"

if port_busy; then
  die "127.0.0.1:$PORT is already in use; not touching it"
fi
pass "loopback port is free"

# Keep Compose from inheriting a caller project or file override.
unset COMPOSE_FILE COMPOSE_PATH_SEPARATOR COMPOSE_PROFILES || true
export COMPOSE_PROJECT_NAME=$project
export DOCKER_DEFAULT_PLATFORM=linux/amd64

# api METHOD PATH OUTFILE [curl args...]  -> prints HTTP status code only.
# Uses the cookie jar, exact Origin on writes, and normal TLS verification.
api() {
  local method=$1 path=$2 out=$3
  shift 3
  curl --noproxy '*' --resolve "$RESOLVE" --cacert "$ca_file" \
    --proto '=https' --tlsv1.2 --silent --show-error --max-time 15 \
    -b "$work/cookies.txt" -c "$work/cookies.txt" \
    -X "$method" -o "$out" -w '%{http_code}' \
    -H 'Accept: application/json' \
    "$@" "$ORIGIN$path"
}

json_ok() {
  python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
sys.exit(0 if eval(sys.argv[2]) else 1)' "$1" "$2" 2>/dev/null
}

json_get() {
  python3 -I -c 'import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
print(eval(sys.argv[2]))' "$1" "$2"
}

fetch_ca() {
  ca_file="$work/ca.crt"
  compose exec -T formalys cat /data/home/tls/ca.crt > "$ca_file" \
    || die "could not read the kit CA certificate"
  chmod 644 "$ca_file"
  [[ -s $ca_file ]] || die "kit CA certificate is empty"
  grep -q 'BEGIN CERTIFICATE' "$ca_file" || die "kit CA certificate is not PEM"
}

wait_ready() {
  local i code
  for ((i = 0; i < 90; i++)); do
    if [[ -n $ca_file && -f $ca_file ]]; then
      code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$ca_file" \
        --proto '=https' --tlsv1.2 --silent --max-time 2 \
        -o /dev/null -w '%{http_code}' "$ORIGIN/api/context" 2>/dev/null) || code=000
      [[ $code == 200 ]] && return 0
    fi
    sleep 0.5
  done
  return 1
}

stopped_ok() {
  local code
  if [[ -z $ca_file || ! -f $ca_file ]]; then
    port_busy && return 1
    return 0
  fi
  code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$ca_file" \
    --silent --max-time 2 -o /dev/null -w '%{http_code}' "$ORIGIN/api/context" 2>/dev/null) || code=000
  [[ $code != 200 ]]
}

wait_port_free() {
  local i
  for ((i = 0; i < 40; i++)); do
    port_busy || return 0
    sleep 0.25
  done
  return 1
}

# ---- bring up isolated project --------------------------------------------

started=1
compose up -d --build --wait >/dev/null || die "compose up failed"
pass "compose up"

fetch_ca
wait_ready || die "server did not answer on $ORIGIN"
pass "health over trusted HTTPS"

code=$(api GET /api/context "$work/resp.json") || die "GET /api/context request failed"
[[ $code == 200 ]] || die "GET /api/context returned $code"
json_ok "$work/resp.json" "d.get('origin') == '$ORIGIN' and d.get('env') == 'DEV' and d.get('instance') == 'home'" \
  || die "context does not match origin, instance or DEV"
pass "public context over trusted HTTPS"

# Capture the key privately; never print it.
compose exec -T formalys ./formalys-home key > "$work/key.txt" 2>/dev/null \
  || die "key command failed"
chmod 600 "$work/key.txt"
key=$(tr -d '\r\n' < "$work/key.txt")
rm -f -- "$work/key.txt"
[[ $key =~ ^[0-9a-f]{64}$ ]] || die "key command did not return a 64-character key"
pass "key captured"

# ---- login checks ---------------------------------------------------------

code=$(curl --noproxy '*' --resolve "$RESOLVE" --cacert "$ca_file" \
  --proto '=https' --tlsv1.2 --silent --max-time 15 -o "$work/resp.json" -w '%{http_code}' \
  "$ORIGIN/api/form") || die "unauthenticated request failed"
[[ $code == 401 ]] || die "GET /api/form without a session returned $code"
pass "unauthenticated form is rejected"

code=$(printf '%s' '{"key":"0000000000000000000000000000000000000000000000000000000000000000"}' \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "bad-key login request failed"
[[ $code == 401 ]] || die "wrong key was not rejected (status $code)"
pass "wrong key is rejected"

: > "$work/cookies.txt"
code=$(printf '%s' "{\"key\":\"$key\"}" \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "login request failed"
[[ $code == 200 ]] || die "login returned $code"
json_ok "$work/resp.json" "d.get('ok') is True" || die "login reply was not ok"
pass "login with stdin key"

FORM_CHECK="d.get('app') == 'inventory' and d.get('title') == 'Inventory' and d.get('editable') is True and d.get('can_write') is True and [{key: value for key, value in field.items() if key != 'id'} for field in d.get('fields', [])] == [{'label': 'Item', 'kind': 'text', 'required': True}] and all('id' not in field or field['id'].startswith('isv.') for field in d['fields'])"

code=$(api GET /api/form "$work/form.json") || die "GET /api/form request failed"
[[ $code == 200 ]] || die "GET /api/form returned $code"
json_ok "$work/form.json" "$FORM_CHECK" || die "inventory form does not match the starter form"
rev=$(json_get "$work/form.json" "d['revision']")
pass "inventory form (revision $rev)"

code=$(printf '%s' "{\"op\":\"create\",\"revision\":$rev,\"values\":[\"smoke-item-one\"]}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "create record request failed"
[[ $code == 200 ]] || die "create record returned $code"
json_ok "$work/resp.json" "d.get('ok') is True and d.get('version') == 1" || die "create record reply unexpected"
rec_id=$(json_get "$work/resp.json" "d['id']")
pass "record create"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed"
[[ $code == 200 ]] || die "list records returned $code"
json_ok "$work/resp.json" "d.get('total') == 1 and d['records'][0]['id'] == $rec_id and d['records'][0]['values'] == ['smoke-item-one']" \
  || die "record list does not show the created record"
pass "record read"

code=$(printf '%s' "{\"op\":\"update\",\"id\":$rec_id,\"version\":1,\"revision\":$rev,\"values\":[\"smoke-item-two\"]}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "update record request failed"
[[ $code == 200 ]] || die "update record returned $code"
json_ok "$work/resp.json" "d.get('ok') is True and d.get('version') == 2" || die "update record reply unexpected"
pass "record update"

# ---- restart persistence --------------------------------------------------

compose restart >/dev/null || die "compose restart failed"
fetch_ca
wait_ready || die "server did not answer after restart"
pass "restart"

: > "$work/cookies.txt"
code=$(printf '%s' "{\"key\":\"$key\"}" \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "re-login request failed"
[[ $code == 200 ]] || die "re-login returned $code"
pass "re-login after restart"

code=$(api GET /api/form "$work/form.json") || die "GET /api/form request failed after restart"
[[ $code == 200 ]] || die "GET /api/form returned $code after restart"
json_ok "$work/form.json" "$FORM_CHECK and d['revision'] == $rev" \
  || die "inventory form changed across restart"
pass "inventory form survives restart"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed after restart"
[[ $code == 200 ]] || die "list records returned $code after restart"
json_ok "$work/resp.json" "d.get('total') == 1 and d['records'][0]['id'] == $rec_id and d['records'][0]['version'] == 2 and d['records'][0]['values'] == ['smoke-item-two']" \
  || die "updated record did not persist across restart"
pass "record persists across restart"

# ---- stop, backup, start --------------------------------------------------

compose stop >/dev/null || die "compose stop failed"
wait_port_free || die "loopback port still busy after stop"
stopped_ok || die "server still answers after stop"
pass "stop"

compose run --rm --no-deps formalys backup >/dev/null || die "backup failed"
pass "backup"

compose start --wait >/dev/null 2>&1 || compose start >/dev/null || die "compose start failed"
fetch_ca
wait_ready || die "server did not answer after backup"
pass "start after backup"

: > "$work/cookies.txt"
code=$(printf '%s' "{\"key\":\"$key\"}" \
  | api POST /api/login "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "re-login after backup failed"
[[ $code == 200 ]] || die "re-login after backup returned $code"
pass "re-login after backup"

code=$(api GET "/api/records?page=1&q=smoke-item" "$work/resp.json") || die "list records request failed after backup"
[[ $code == 200 ]] || die "list records returned $code after backup"
json_ok "$work/resp.json" "d.get('total') == 1 and d['records'][0]['id'] == $rec_id and d['records'][0]['version'] == 2 and d['records'][0]['values'] == ['smoke-item-two']" \
  || die "updated record did not persist across backup"
pass "record persists across backup"

code=$(printf '%s' "{\"op\":\"delete\",\"id\":$rec_id,\"version\":2,\"revision\":$rev}" \
  | api POST /api/records "$work/resp.json" -H 'Content-Type: application/json' \
      -H "Origin: $ORIGIN" --data-binary @-) || die "delete record request failed"
[[ $code == 200 ]] || die "delete record returned $code"
pass "record delete"

compose stop >/dev/null || die "final stop failed"
wait_port_free || die "loopback port still busy after final stop"
pass "final stop"

unset key
echo "PASS compose package test: $name"
