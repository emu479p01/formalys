# Shared helpers for Formalys 1.0 Home/Compose kit tests.
# shellcheck shell=bash

p2_die() { echo "${P2_NAME:-test}: $*" >&2; exit 1; }
p2_pass() { echo "PASS $*"; }

p2_free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

p2_supports_instance() {
  local bin=$1
  "$bin" instance check --state-dir /nonexistent-formalys-test >/dev/null 2>&1
  local rc=$?
  # A missing subcommand usually exits 2 with usage; our fake/P1 exits 1.
  "$bin" --about >/dev/null 2>&1 || return 1
  if "$bin" 2>&1 | grep -q 'instance init'; then
    return 0
  fi
  "$bin" instance >/dev/null 2>&1
  rc=$?
  [[ $rc -ne 127 ]]
}

p2_cc_static() {
  local out=$1 src=$2
  local zig
  zig=$(python3 -c 'import os,pwd; print(os.path.join(pwd.getpwuid(os.getuid()).pw_dir, ".local/share/formalys-build/ziglang/zig"))')
  if [[ -x $zig ]]; then
    "$zig" cc -target x86_64-linux-musl -static -o "$out" "$src"
  else
    local cc=${CC:-cc}
    "$cc" -static -o "$out" "$src"
  fi
  chmod 0755 "$out"
}

p2_install_fake() {
  local dest=$1
  local repo=$2
  local py="$repo/tests/deploy/fake-formalys-web.py"
  [[ -f $py ]] || p2_die "missing fake binary $py"
  p2_cc_static "$dest" "$repo/tests/deploy/fake-formalys-web.c"
  export FORMALYS_FAKE_PY
  FORMALYS_FAKE_PY=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$py")
}

p2_maybe_fake() {
  local bin=$1 repo=$2
  if python3 -c 'import sys; d=open(sys.argv[1],"rb").read(); sys.exit(0 if b"FORMALYS_FAKE_PY" in d or b"Test double for" in d else 1)' "$bin"; then
    export FORMALYS_FAKE_PY
    FORMALYS_FAKE_PY=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$repo/tests/deploy/fake-formalys-web.py")
    printf 'fake\n'
    return 0
  fi
  if "$bin" --about 2>/dev/null | grep -q '"schema":11\|"schema": 11'; then
    if "$bin" instance check --state-dir /no-such-formalys-test >/dev/null 2>&1 || \
       "$bin" instance --help >/dev/null 2>&1; then
      printf 'real\n'
      return 0
    fi
  fi
  p2_install_fake "$bin" "$repo"
  printf 'fake\n'
}

p2_init_local() {
  local launcher=$1 password_file=$2 instance=$3 env=$4 origin=$5 email=$6
  "$launcher" init --unattended \
    --instance "$instance" --env "$env" --origin "$origin" \
    --owner-email "$email" --mode local --password-file "$password_file"
}

p2_no_demo() {
  local db=$1
  python3 - "$db" <<'PY'
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True)
tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
if "accounts" in tables:
    n = db.execute("SELECT count(*) FROM accounts WHERE email LIKE '%alice%'").fetchone()[0]
    assert n == 0, "alice account present"
if "apps" in tables:
    n = db.execute("SELECT count(*) FROM apps").fetchone()[0]
    assert n == 0, "apps present on a fresh install"
if "principals" in tables:
    raise SystemExit("legacy principals table present")
text = open(sys.argv[1], "rb").read()
assert b"alice" not in text
assert b"inventory" not in text
print("ok")
PY
}
