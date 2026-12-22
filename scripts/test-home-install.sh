#!/usr/bin/env bash
# Runnable coverage of the 12 installation rows:
# DEV/UAT/PROD x Home/Compose x password file/setup code.
# Usage: scripts/test-home-install.sh [formalys-web]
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
serve_pid=""
cleanup() {
  if [[ -n ${serve_pid:-} ]]; then
    kill -TERM "$serve_pid" >/dev/null 2>&1 || true
    wait "$serve_pid" >/dev/null 2>&1 || true
  fi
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
  p2_build_web "$pkg/formalys-web" "1.0.0" "$repo"
fi
p2_require_real "$pkg/formalys-web"
export HOME="$work/home-test"

password_file="$work/owner-password-test"
printf 'owner-password-test\n' >"$password_file"
chmod 600 "$password_file"

have_docker=0
if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  have_docker=1
fi

row_no=0
for kit in Home Compose; do
  for env in DEV UAT PROD; do
    for cred in password setup-code; do
      row_no=$((row_no + 1))
      port=$(p2_free_port)
      origin="https://formalys.test:${port}"
      listen="127.0.0.1:${port}"
      state="$work/row-${row_no}-${kit}-${env}-${cred}-test"
      mkdir -p -- "$state"
      export FORMALYS_HOME="$state"
      export FORMALYS_ORIGIN="$origin"
      export FORMALYS_LISTEN="$listen"
      export FORMALYS_INSTANCE="test${row_no}"
      export FORMALYS_ENV="$env"
      export FORMALYS_OWNER_EMAIL=owner@example.test
      unset FORMALYS_PASSWORD_FILE FORMALYS_SETUP_CODE || true
      if [[ $kit == Compose ]]; then
        export FORMALYS_VOLUME="$work/volume-${row_no}-test"
        mkdir -p -- "$FORMALYS_VOLUME"
      else
        unset FORMALYS_VOLUME || true
      fi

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
        if FORMALYS_HOME="$legacy" "$pkg/formalys-home" init --unattended \
          --instance "test${row_no}" --env "$env" --origin "$origin" \
          --owner-email owner@example.test --password-file "$password_file" \
          >"$work/legacy.out" 2>"$work/legacy.err"; then
          p2_die "row $row_no accepted 0.32 Home state"
        fi
        grep -F -q "$legacy" "$work/legacy.err" || p2_die "row $row_no did not name the folder"
        [[ $(sha256sum "$legacy/formalys.db") == "$before_sum" ]] || p2_die "row $row_no changed 0.32 folder"
      fi

      if [[ $kit == Compose ]]; then
        if [[ $cred == password ]]; then
          export FORMALYS_PASSWORD_FILE="$password_file"
        else
          export FORMALYS_SETUP_CODE=1
        fi
        (cd -- "$pkg" && ./entrypoint.sh serve) >"$work/init.out" 2>"$work/init.err" &
        serve_pid=$!
        started_home=$pkg
        ready=0
        for _ in $(seq 1 80); do
          if p2_curl "$origin" "$state/tls/ca.crt" -o /dev/null "$origin/api/health" 2>/dev/null; then
            ready=1
            break
          fi
          sleep 0.25
        done
        [[ $ready == 1 ]] || p2_die "row $row_no entrypoint serve did not become ready"
        init_out=$(cat "$work/init.out")
        if [[ $cred == setup-code ]]; then
          ! grep -qi 'setup code:' "$work/init.out" "$work/init.err" || p2_die "entrypoint logged a setup code"
          kill -TERM "$serve_pid"
          wait "$serve_pid" || true
          serve_pid=""
          init_out="setup code: $("$pkg/entrypoint.sh" setup-code)"
          (cd -- "$pkg" && exec ./entrypoint.sh serve) >>"$work/init.out" 2>>"$work/init.err" &
          serve_pid=$!
          for _ in $(seq 1 80); do
            if p2_curl "$origin" "$state/tls/ca.crt" -o /dev/null "$origin/api/health" 2>/dev/null; then
              break
            fi
            sleep 0.25
          done
        fi
      else
        init_args=(init --unattended --instance "test${row_no}" --env "$env" --origin "$origin" --owner-email owner@example.test)
        if [[ $cred == password ]]; then
          init_args+=(--password-file "$password_file")
        else
          init_args+=(--setup-code)
        fi
        init_out=$("$pkg/formalys-home" "${init_args[@]}")
        started_home=$pkg
        "$pkg/formalys-home" start >/dev/null
      fi

      p2_no_demo "$state/web.db" >/dev/null
      "$pkg/formalys-web" instance check --state-dir "$state" >/dev/null
      read -r owners pending <<<"$(p2_owner_state "$state/web.db")"
      if [[ $cred == password ]]; then
        [[ $owners == 1 && -z $pending ]] || p2_die "row $row_no password init did not create one owner"
      else
        printf '%s\n' "$init_out" | grep -q 'setup code:' || p2_die "row $row_no setup code missing"
        [[ $owners == 0 && $pending == owner@example.test ]] || p2_die "row $row_no setup-code claim is not pending"
      fi

      if [[ $cred == password ]]; then
        code=$(p2_curl "$origin" "$state/tls/ca.crt" \
          -o "$work/login.json" -w '%{http_code}' \
          -H 'Content-Type: application/json' -H "Origin: $origin" \
          --data '{"email":"owner@example.test","password":"owner-password-test"}' \
          "$origin/api/login")
        [[ $code == 200 ]] || p2_die "row $row_no password login failed ($code)"
        p2_secret_scan "owner-password-test" "$state/log/serve.log" "$work/login.json"
      else
        setup_code=$(printf '%s\n' "$init_out" | awk '/setup code:/{print $3}')
        code=$(p2_curl "$origin" "$state/tls/ca.crt" \
          -o "$work/setup-complete.json" -w '%{http_code}' \
          -H 'Content-Type: application/json' -H "Origin: $origin" \
          --data "{\"code\":\"$setup_code\",\"email\":\"owner@example.test\",\"password\":\"owner-password-test\"}" \
          "$origin/api/setup/complete")
        [[ $code == 200 ]] || p2_die "row $row_no setup complete failed ($code)"
        p2_secret_scan "$setup_code" "$state/log/serve.log"
      fi

      if [[ $kit == Compose ]]; then
        kill -TERM "$serve_pid" >/dev/null 2>&1 || true
        wait "$serve_pid" >/dev/null 2>&1 || true
        serve_pid=""
        (cd -- "$pkg" && ./formalys-home stop) >/dev/null 2>&1 || true
      else
        "$pkg/formalys-home" stop >/dev/null
      fi
      started_home=""
      "$pkg/formalys-home" start >/dev/null
      started_home=$pkg
      read -r owners pending <<<"$(p2_owner_state "$state/web.db")"
      [[ $owners == 1 && -z $pending ]] || p2_die "row $row_no restart did not keep one owner"
      code=$(p2_curl "$origin" "$state/tls/ca.crt" \
        -o "$work/setup.json" -w '%{http_code}' "$origin/api/setup/status")
      [[ $code == 200 ]] || p2_die "row $row_no setup status failed ($code)"
      python3 - "$work/setup.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("required") is False
assert "mode" not in d
assert d.get("signIn",{}).get("password") is True
PY

      p2_curl "$origin" "$state/tls/ca.crt" \
        -c "$work/cookies" -o /dev/null \
        -H 'Content-Type: application/json' -H "Origin: $origin" \
        --data '{"email":"owner@example.test","password":"owner-password-test"}' \
        "$origin/api/login"
      code=$(p2_curl "$origin" "$state/tls/ca.crt" \
        -b "$work/cookies" -o "$work/me.json" -w '%{http_code}' \
        "$origin/api/me")
      [[ $code == 200 ]] || p2_die "row $row_no owner session failed ($code)"
      code=$(p2_curl "$origin" "$state/tls/ca.crt" \
        -o "$work/deny.json" -w '%{http_code}' "$origin/api/me")
      [[ $code == 401 || $code == 403 ]] || p2_die "row $row_no denied request was not refused ($code)"

      "$pkg/formalys-home" stop >/dev/null
      started_home=""
      if [[ $kit == Compose && $have_docker -eq 0 ]]; then
        p2_pass "install row $row_no $kit $env $cred (entrypoint only; no Docker engine)"
      else
        p2_pass "install row $row_no $kit $env $cred"
      fi
    done
  done
done
[[ $row_no -eq 12 ]] || p2_die "expected 12 install rows, ran $row_no"

if (( have_docker )); then
  echo "test-install: 12 rows ok"
else
  echo "test-install: 12 rows ok (Compose rows ran only against the entrypoint; no Docker engine)"
fi
