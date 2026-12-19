#!/usr/bin/env bash
# Container entrypoint for Formalys Home (synthetic DEV).
#   serve          (default) initialize state if needed, then run the server
#   backup         copy the stopped database; refuses while the server is running
#   verify-backup  NAME  offline backup checks (stopped Home required)
#   recover        NAME  publish recovered database under recovered/NAME
# Works from whatever directory holds formalys-home and formalys-web.
set -euo pipefail
umask 077

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
export FORMALYS_HOME="${FORMALYS_HOME:-/data/home}"

usage() {
  echo "usage: entrypoint.sh [serve|backup|verify-backup NAME|recover NAME]" >&2
  exit 2
}

cmd=${1:-serve}

case "$cmd" in
  serve)
    [[ $# -le 1 ]] || usage
    ./formalys-home init
    exec ./formalys-web serve "$FORMALYS_HOME/formalys.db" home DEV \
      https://formalys.test:18443 \
      "$FORMALYS_HOME/tls/server.crt" "$FORMALYS_HOME/tls/server.key"
    ;;
  backup)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home backup
    ;;
  verify-backup|recover)
    [[ $# -eq 2 ]] || usage
    exec ./formalys-home "$cmd" "$2"
    ;;
  *)
    usage
    ;;
esac