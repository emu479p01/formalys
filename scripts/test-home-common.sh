# Shared helpers for Formalys 1.0 Home/Compose kit tests.
# shellcheck shell=bash

p2_die() { echo "${P2_NAME:-test}: $*" >&2; exit 1; }
p2_pass() { echo "PASS $*"; }

p2_free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

p2_build_env() {
  # shellcheck disable=SC1091
  source "$HOME/.local/share/formalys-build/env"
  export CARGO_INCREMENTAL=0
}

p2_build_web() {
  local dest=$1 version=$2 repo=$3
  p2_build_env
  (
    cd -- "$repo"
    export FORMALYS_BUILD_VERSION="$version"
    export FORMALYS_BUILD_SCHEMA=11
    export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-$HOME/.local/share/formalys-build/musl-cc}"
    # The shared build env sets CC to a glibc wrapper. Leave the musl linker to rustc.
    unset CC
    unset CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER
    cargo build --locked --release --target x86_64-unknown-linux-musl --bin formalys-web
  )
  local built="${CARGO_TARGET_DIR:-$repo/target}/x86_64-unknown-linux-musl/release/formalys-web"
  [[ -x $built ]] || p2_die "real formalys-web binary was not built"
  install -m 0755 "$built" "$dest"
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
  "$bin" --about >/dev/null 2>&1 || p2_die "binary does not support --about"
}

p2_no_demo() {
  local db=$1
  python3 - "$db" <<'PY'
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
for required in ("FW_Account", "FW_InstanceOwner", "FW_PendingClaim", "FW_Session", "FW_AuthConfig"):
    if required not in tables:
        raise SystemExit("missing table %s" % required)
if "principals" in tables:
    raise SystemExit("legacy principals table present")
print("ok")
PY
}

p2_owner_state() {
  python3 - "$1" <<'PY'
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
owners = db.execute("SELECT count(*) FROM FW_InstanceOwner").fetchone()[0]
pending = db.execute("SELECT email FROM FW_PendingClaim WHERE id=1").fetchone()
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
