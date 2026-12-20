#!/usr/bin/env bash
# Container entrypoint for a Formalys instance (synthetic data).
#   serve          (default) initialize state if needed, then run the server
#   backup         copy the stopped database; refuses while the server is running
#   verify-backup  NAME  offline backup checks (stopped Home required)
#   recover        NAME  publish recovered database under recovered/NAME
#   move-origin    NEW   change the stored origin while the server is stopped
#   health         container healthcheck against the live /api/context
#   versions       list staged and selected application versions
#   update-check   advisory signed-release discovery
#   update-fetch   stage a signed version from the network or an offline bundle
#   update-apply   record a pending switch; the next serve completes it
#   rollback       record a pending return to the previous healthy version
#   update-operator grant|revoke|list   manage browser update grants
# Works from whatever directory holds formalys-home and formalys-web.
set -euo pipefail
umask 077

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
export FORMALYS_HOME="${FORMALYS_HOME:-/data/home}"

usage() {
  echo "usage: entrypoint.sh [serve|backup|verify-backup NAME|recover NAME|move-origin NEW|health|versions|update-check|update-fetch|update-apply VERSION|rollback|update-operator ...]" >&2
  exit 2
}

read_runtime() {
  local config="${FORMALYS_HOME}/config"
  local parsed
  ORIGIN="${FORMALYS_ORIGIN:-https://formalys.test:18443}"
  MODE="${FORMALYS_MODE:-tls}"
  LISTEN="${FORMALYS_LISTEN:-127.0.0.1:18443}"
  INSTANCE="${FORMALYS_INSTANCE:-home}"
  ENV_NAME="${FORMALYS_ENV:-DEV}"
  if [[ -f $config ]]; then
    parsed=$(python3 - "$config" <<'PY'
import sys
path = sys.argv[1]
vals = {}
with open(path, encoding="utf-8") as fh:
    for raw in fh:
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        vals[key] = value
print(vals.get("origin", ""))
print(vals.get("mode", ""))
print(vals.get("listen", ""))
print(vals.get("instance", "home"))
print(vals.get("env", "DEV"))
PY
    )
    ORIGIN=$(printf '%s\n' "$parsed" | sed -n '1p')
    MODE=$(printf '%s\n' "$parsed" | sed -n '2p')
    LISTEN=$(printf '%s\n' "$parsed" | sed -n '3p')
    INSTANCE=$(printf '%s\n' "$parsed" | sed -n '4p')
    ENV_NAME=$(printf '%s\n' "$parsed" | sed -n '5p')
  fi
  [[ -n $ORIGIN && -n $MODE && -n $LISTEN && -n $INSTANCE && -n $ENV_NAME ]] || {
    echo "stored instance config is incomplete" >&2
    exit 1
  }
}

origin_port() {
  local rest=${ORIGIN#https://}
  if [[ $rest == *:* ]]; then
    printf '%s\n' "${rest##*:}"
  else
    printf '\n'
  fi
}

pass_listen_flag() {
  local port
  port=$(origin_port)
  if [[ -z $port ]]; then
    return 0
  fi
  [[ $LISTEN != "127.0.0.1:${port}" ]]
}

cmd=${1-serve}

case "$cmd" in
  serve)
    [[ $# -le 1 ]] || usage
    ./formalys-home init
    if [[ -f ./formalys-runner.py && ! -L ./formalys-runner.py ]]; then
      exec ./formalys-home serve
    fi
    read_runtime
    extra=()
    if pass_listen_flag; then
      extra=(--listen "$LISTEN")
    fi
    if [[ $MODE == proxy ]]; then
      exec ./formalys-web serve-proxy "$FORMALYS_HOME/formalys.db" "$INSTANCE" "$ENV_NAME" \
        "$ORIGIN" "${extra[@]}"
    fi
    exec ./formalys-web serve "$FORMALYS_HOME/formalys.db" "$INSTANCE" "$ENV_NAME" \
      "$ORIGIN" \
      "$FORMALYS_HOME/tls/server.crt" "$FORMALYS_HOME/tls/server.key" \
      "${extra[@]}"
    ;;
  backup)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home backup
    ;;
  verify-backup|recover)
    [[ $# -eq 2 ]] || usage
    exec ./formalys-home "$cmd" "$2"
    ;;
  move-origin)
    [[ $# -eq 2 ]] || usage
    exec ./formalys-home move-origin "$2"
    ;;
  health)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home health
    ;;
  versions)
    shift
    exec ./formalys-home versions "$@"
    ;;
  update-check)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home update-check
    ;;
  update-fetch)
    shift
    exec ./formalys-home update-fetch "$@"
    ;;
  update-apply)
    [[ $# -eq 2 ]] || usage
    exec ./formalys-home update-apply "$2"
    ;;
  rollback)
    shift
    exec ./formalys-home rollback "$@"
    ;;
  update-operator)
    shift
    exec ./formalys-home update-operator "$@"
    ;;
  *)
    usage
    ;;
esac
