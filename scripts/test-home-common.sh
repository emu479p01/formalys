# Shared helpers for Formalys 1.0 Home/Compose kit tests.
# shellcheck shell=bash

p2_die() { echo "${P2_NAME:-test}: $*" >&2; exit 1; }
p2_pass() { echo "PASS $*"; }

p2_free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

p2_build_env() {
  # The local toolchain file is optional: CI already has cargo on PATH.
  # It must be sourced from inside the checkout, which selects the target directory.
  if [[ -f $HOME/.local/share/formalys-build/env ]]; then
    # shellcheck disable=SC1091
    source "$HOME/.local/share/formalys-build/env"
  fi
  export CARGO_INCREMENTAL=0
}

p2_musl_env() {
  p2_build_env
  # The shared env sets CC to a glibc wrapper. Musl needs its own compiler.
  unset CC
  local musl_cc=$HOME/.local/share/formalys-build/musl-cc
  local musl_ar=$HOME/.local/share/formalys-build/ar
  if [[ -x $musl_cc ]]; then
    export CC_x86_64_unknown_linux_musl=$musl_cc
  elif command -v musl-gcc >/dev/null 2>&1; then
    export CC_x86_64_unknown_linux_musl
    CC_x86_64_unknown_linux_musl=$(command -v musl-gcc)
  fi
  if [[ -x $musl_ar ]]; then
    export AR_x86_64_unknown_linux_musl=$musl_ar
  fi
  # rust-lld lives in the toolchain, not on PATH. Use it whenever the local
  # musl wrapper exists; CI keeps musl-gcc and the default linker.
  if [[ -x $musl_cc ]]; then
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C link-self-contained=yes"
  fi
}

p2_build_web() {
  local dest=$1 version=$2 repo=$3
  (
    cd -- "$repo"
    p2_musl_env
    export FORMALYS_BUILD_VERSION="$version"
    unset FORMALYS_BUILD_SCHEMA
    cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
    install -m 0755 "${CARGO_TARGET_DIR:-$repo/target}/x86_64-unknown-linux-musl/release/formalys-web" "$dest"
  ) || p2_die "real formalys-web binary was not built"
  local about
  about=$("$dest" --about) || p2_die "built binary does not support --about"
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); sys.exit(0 if d.get("version")==sys.argv[2] and d.get("schema")==11 else 1)' "$about" "$version" \
    || p2_die "built binary --about is not $version schema 11"
}

p2_require_real() {
  local bin=$1
  if python3 -c 'import sys; d=open(sys.argv[1],"rb").read(); sys.exit(0 if b"FORMALYS_FAKE_PY" in d or b"Test double for" in d else 1)' "$bin"; then
    p2_die "fake formalys-web binary is not allowed"
  fi
  local about
  about=$("$bin" --about) || p2_die "binary does not support --about"
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); sys.exit(0 if d.get("schema")==11 else 1)' "$about" \
    || p2_die "binary --about schema is not 11"
}

p2_no_demo() {
  local db=$1
  python3 - "$db" <<'PY'
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
for required in ("FW_Account", "FW_InstanceOwner", "FW_PendingSetup", "FW_Session", "FW_AuthConfig"):
    if required not in tables:
        raise SystemExit("missing table %s" % required)
if "principals" in tables:
    raise SystemExit("legacy principals table present")
if "FW_Artifact" not in tables:
    raise SystemExit("missing FW_Artifact table")
if db.execute("SELECT count(*) FROM FW_Artifact").fetchone() != (0,):
    raise SystemExit("fresh install has sample artifacts")
accounts = db.execute("SELECT id, email FROM FW_Account").fetchall()
expected = db.execute(
    "SELECT a.id, c.owner_email FROM FW_InstanceOwner o JOIN FW_Account a ON a.id=o.account_id "
    "JOIN FW_AuthConfig c ON c.id=1"
).fetchall()
if accounts != expected:
    raise SystemExit("fresh install has unexpected accounts")
print("ok")
PY
}

p2_owner_state() {
  python3 - "$1" <<'PY'
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
owners = db.execute("SELECT count(*) FROM FW_InstanceOwner").fetchone()[0]
pending = db.execute("SELECT email FROM FW_PendingSetup WHERE id=1").fetchone()
print("%s %s" % (owners, pending[0] if pending else ""))
PY
}

p2_curl() {
  local origin=$1 cacert=$2
  shift 2
  local port host
  host=${origin#https://}
  port=443
  if [[ $host == *:* ]]; then
    port=${host##*:}
    host=${host%%:*}
  fi
  curl --noproxy '*' --resolve "${host}:${port}:127.0.0.1" --cacert "$cacert" \
    --silent --show-error --max-time 8 "$@"
}

p2_secret_scan() {
  local secret=$1
  shift
  local path
  for path in "$@"; do
    [[ -e $path ]] || continue
    if grep -F -q -- "$secret" "$path" 2>/dev/null; then
      p2_die "secret appeared in $path"
    fi
  done
}

p2_refuse_build_override() {
  local script=$1 name value out
  shift
  for name in FORMALYS_BUILD_VERSION FORMALYS_BUILD_SCHEMA; do
    value=9.9.9
    [[ $name == FORMALYS_BUILD_VERSION ]] || value=11
    if out=$(env "$name=$value" "$script" "$@" 2>&1); then
      p2_die "$script ran while $name was set"
    fi
    grep -qF "refusing to run while $name is set" <<<"$out" \
      || p2_die "$script did not refuse $name"
  done
}
