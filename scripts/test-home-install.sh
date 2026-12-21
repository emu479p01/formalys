#!/usr/bin/env bash
# Runnable coverage of the 18 Install.csv rows.
# Usage: scripts/test-home-install.sh [formalys-web]
# Home rows use a temporary Home state. Compose rows use a temporary volume
# directory and the Compose entrypoint; Docker is not started.
set -euo pipefail
export LC_ALL=C
P2_NAME=test-install
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$script_dir/.." && pwd)
# shellcheck source=test-home-common.sh
source "$script_dir/test-home-common.sh"

umask 077
work=$(mktemp -d /tmp/formalys-install-test.XXXXXX)
chmod 700 "$work"
started_home=""
cleanup() {
  if [[ -n ${started_home:-} && -x $started_home/formalys-home ]]; then
    (cd -- "$started_home" && ./formalys-home stop) >/dev/null 2>&1 || true
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

pkg="$work/kit-test"
mkdir -p -- "$pkg" "$work/home-test"
install -m 0755 "$repo/deploy/home/formalys-home" "$pkg/formalys-home"
install -m 0755 "$repo/deploy/home/formalys-runner.py" "$pkg/formalys-runner.py"
install -m 0755 "$repo/deploy/compose/entrypoint.sh" "$pkg/entrypoint.sh"
if [[ $# -ge 1 ]]; then
  install -m 0755 "$1" "$pkg/formalys-web"
else
  install -m 0755 "$repo/tests/deploy/fake-formalys-web.py" "$pkg/formalys-web"
fi
kind=$(p2_maybe_fake "$pkg/formalys-web" "$repo")
echo "binary: $kind"
if [[ $kind == fake ]]; then
  echo "NOTE: Install.csv rows were tested with the fake binary in tests/deploy"
fi
export HOME="$work/home-test"

csv="$repo/tests/parity/reference/inputs/Install.csv"
[[ -f $csv ]] || p2_die "missing Install.csv"

password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"
secret_file="$work/oidc-secret-test"
printf 'oidc-secret-test\n' >"$secret_file"
chmod 600 "$secret_file"

row_no=0
csv_rows="$work/install-rows.csv"
python3 - "$csv" "$csv_rows" <<'PY'
import sys
src, dest = sys.argv[1:]
text = open(src, encoding="utf-8-sig").read()
open(dest, "w", encoding="utf-8").write(text)
PY
while IFS=, read -r kit env mode before after objects provisioning status; do
  [[ $kit == Kit ]] && continue
  row_no=$((row_no + 1))
  port=$(p2_free_port)
  origin="https://formalys.test:${port}"
  listen="127.0.0.1:${port}"
  state="$work/row-${row_no}-${kit}-${env}-${mode}-test"
  mkdir -p -- "$state"
  export FORMALYS_HOME="$state"
  export FORMALYS_ORIGIN="$origin"
  export FORMALYS_LISTEN="$listen"
  export FORMALYS_INSTANCE="test${row_no}"
  export FORMALYS_ENV="$env"
  if [[ $kit == Compose ]]; then
    export FORMALYS_VOLUME="$work/volume-${row_no}-test"
  else
    unset FORMALYS_VOLUME
  fi

  # Every row rejects old state before any write.
  legacy="$work/legacy-${row_no}-test"
  mkdir -p -- "$legacy"
  printf 'legacy-%s' "$row_no" >"$legacy/formalys.db"
  before_sum=$(sha256sum "$legacy/formalys.db")
  if [[ $kit == Compose ]]; then
    mkdir -p -- "$legacy/home"
    mv -- "$legacy/formalys.db" "$legacy/home/formalys.db"
    before_sum=$(sha256sum "$legacy/home/formalys.db")
    if FORMALYS_HOME="$legacy/home" FORMALYS_VOLUME="$legacy" "$pkg/entrypoint.sh" serve \
      >"$work/legacy.out" 2>"$work/legacy.err"; then
      p2_die "row $row_no accepted 0.32 Compose state"
    fi
    grep -F -q "$legacy" "$work/legacy.err" || p2_die "row $row_no did not name the volume"
    [[ $(sha256sum "$legacy/home/formalys.db") == "$before_sum" ]] || p2_die "row $row_no changed 0.32 volume"
  else
    refuse_args=(init --unattended --instance "test${row_no}" --env "$env" --origin "$origin" --owner-email owner@example.test --mode "$mode")
    case $mode in
      local) refuse_args+=(--password-file "$password_file") ;;
      access) refuse_args+=(--access-issuer https://access.example.test --access-aud test-aud) ;;
      oidc) refuse_args+=(--oidc-issuer https://idp.example.test --oidc-client-id test-client --oidc-secret-file "$secret_file") ;;
    esac
    if FORMALYS_HOME="$legacy" "$pkg/formalys-home" "${refuse_args[@]}" \
      >"$work/legacy.out" 2>"$work/legacy.err"; then
      p2_die "row $row_no accepted 0.32 Home state"
    fi
    grep -F -q "$legacy" "$work/legacy.err" || p2_die "row $row_no did not name the folder"
    [[ $(sha256sum "$legacy/formalys.db") == "$before_sum" ]] || p2_die "row $row_no changed 0.32 folder"
  fi

  init_args=(init --unattended --instance "test${row_no}" --env "$env" --origin "$origin" --owner-email owner@example.test --mode "$mode")
  case $mode in
    local) init_args+=(--password-file "$password_file") ;;
    access) init_args+=(--access-issuer https://access.example.test --access-aud test-aud) ;;
    oidc) init_args+=(--oidc-issuer https://idp.example.test --oidc-client-id test-client --oidc-secret-file "$secret_file") ;;
  esac
  "$pkg/formalys-home" "${init_args[@]}" >/dev/null
  p2_no_demo "$state/web.db" >/dev/null

  python3 - "$state/web.db" "$mode" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
mode=sys.argv[2]
row=db.execute("SELECT account_id, pending_email, mode FROM instance_owner").fetchone()
assert row[2]==mode
if mode=="local":
    assert row[0] is not None and row[1] is None
else:
    assert row[0] is None and row[1]=="owner@example.test"
apps=0
if db.execute("SELECT 1 FROM sqlite_master WHERE name='apps'").fetchone():
    apps=db.execute("SELECT count(*) FROM apps").fetchone()[0]
assert apps==0
PY

  started_home=$pkg
  "$pkg/formalys-home" start >/dev/null
  if [[ $mode == local ]]; then
    code=$(curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -o "$work/login.json" -w '%{http_code}' \
      -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"email":"owner@example.test","password":"owner-password-test"}' \
      "$origin/api/login")
    [[ $code == 200 ]] || p2_die "row $row_no local login failed"
  else
    code=$(curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -o "$work/wrong.json" -w '%{http_code}' \
      -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"email":"other@example.test"}' \
      "$origin/api/auth/access/session")
    [[ $code == 403 ]] || p2_die "row $row_no accepted the wrong email"
    # Concurrent claims: two matching requests still leave one owner.
    curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -o "$work/c1.json" -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"email":"owner@example.test"}' "$origin/api/auth/access/session" &
    curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -o "$work/c2.json" -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"email":"owner@example.test"}' "$origin/api/auth/access/session" &
    wait
    python3 - "$state/web.db" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
n=db.execute("SELECT count(*) FROM instance_owner WHERE account_id IS NOT NULL").fetchone()[0]
assert n==1
owners=db.execute("SELECT count(*) FROM accounts").fetchone()[0]
assert owners==1
PY
  fi

  "$pkg/formalys-home" stop >/dev/null
  started_home=""
  "$pkg/formalys-home" start >/dev/null
  started_home=$pkg
  python3 - "$state/web.db" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
n=db.execute("SELECT count(*) FROM instance_owner WHERE account_id IS NOT NULL").fetchone()[0]
assert n==1
pending=db.execute("SELECT pending_email FROM instance_owner").fetchone()[0]
assert pending is None
PY
  code=$(curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
    --silent --max-time 5 -o "$work/setup.json" -w '%{http_code}' "$origin/api/setup/status")
  [[ $code == 200 ]] || p2_die "row $row_no setup status failed"
  python3 - "$work/setup.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("required") is False
PY

  # Separate local code flow starts pending.
  if [[ $mode == local ]]; then
    portc=$(p2_free_port)
    statec="$work/code-${row_no}-test"
    FORMALYS_HOME="$statec" FORMALYS_ORIGIN="https://formalys.test:${portc}" FORMALYS_LISTEN="127.0.0.1:${portc}" \
      "$pkg/formalys-home" init --unattended --instance "testc${row_no}" --env "$env" \
      --origin "https://formalys.test:${portc}" --owner-email owner@example.test --mode local --setup-code >/dev/null
    python3 - "$statec/web.db" <<'PY'
import sqlite3,sys
db=sqlite3.connect(sys.argv[1])
row=db.execute("SELECT account_id, pending_email FROM instance_owner").fetchone()
assert row[0] is None and row[1]
PY
  fi

  # After provisioning on the fake: owner write succeeds. A missing session is denied.
  if [[ $mode == local ]]; then
    curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -c "$work/cookies" -o /dev/null \
      -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"email":"owner@example.test","password":"owner-password-test"}' \
      "$origin/api/login"
    code=$(curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
      --silent --max-time 5 -b "$work/cookies" -o "$work/write.json" -w '%{http_code}' \
      -H 'Content-Type: application/json' -H "Origin: $origin" \
      --data '{"body":"row-test"}' "$origin/api/records")
    [[ $code == 200 ]] || p2_die "row $row_no permitted write failed"
  fi
  code=$(curl --noproxy '*' --resolve "formalys.test:${port}:127.0.0.1" --cacert "$state/tls/ca.crt" \
    --silent --max-time 5 -o "$work/deny.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' -H "Origin: $origin" \
    --data '{"body":"row-test"}' "$origin/api/records")
  [[ $code == 401 || $code == 403 ]] || p2_die "row $row_no denied write was not refused"

  "$pkg/formalys-home" stop >/dev/null
  started_home=""
  p2_pass "Install.csv row $row_no $kit $env $mode"
done < "$csv_rows"
[[ $row_no -eq 18 ]] || p2_die "expected 18 Install.csv rows, ran $row_no"

echo "test-install: 18 rows ok"
