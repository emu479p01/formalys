#!/usr/bin/env bash
# Container entrypoint for a Formalys 1.0 instance.
#   serve          initialize a fresh volume if needed, then run the server
#   backup         copy a stopped backup set
#   verify-backup  NAME
#   recover        NAME
#   move-origin    NEW
#   health
#   versions / update-check / update-fetch / update-apply / rollback
#   update-operator grant|revoke|list
#   setup-code / recover-owner EMAIL / key-export
set -euo pipefail
umask 077

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
export FORMALYS_HOME="${FORMALYS_HOME:-/data/home}"
export FORMALYS_VOLUME="${FORMALYS_VOLUME:-/data}"

usage() {
  echo "usage: entrypoint.sh [serve|backup|verify-backup NAME|recover NAME|move-origin NEW|health|versions|update-check|update-fetch|update-apply VERSION|rollback|update-operator ...|setup-code|recover-owner EMAIL|key-export]" >&2
  exit 2
}

refuse_legacy() {
  local home=$FORMALYS_HOME
  if [[ -e $home/formalys.db || -e $home/alice-designer.key ]]; then
    echo "refusing 0.32 state in volume ${FORMALYS_VOLUME}; choose a new volume. The old state was not changed." >&2
    exit 1
  fi
  if [[ -e $home/current.json && ! -e $home/instance.json ]]; then
    echo "refusing 0.32 state in volume ${FORMALYS_VOLUME}; choose a new volume. The old state was not changed." >&2
    exit 1
  fi
}

init_args() {
  local -a args=(init --unattended)
  [[ -n ${FORMALYS_INSTANCE:-} ]] || { echo "missing setting: instance name" >&2; exit 1; }
  [[ -n ${FORMALYS_ENV:-} ]] || { echo "missing setting: environment" >&2; exit 1; }
  [[ -n ${FORMALYS_ORIGIN:-} ]] || { echo "missing setting: origin" >&2; exit 1; }
  [[ -n ${FORMALYS_SIGNIN_MODE:-} ]] || { echo "missing setting: sign-in mode" >&2; exit 1; }
  [[ -n ${FORMALYS_OWNER_EMAIL:-} ]] || { echo "missing setting: owner email" >&2; exit 1; }
  args+=(--instance "$FORMALYS_INSTANCE" --env "$FORMALYS_ENV" --origin "$FORMALYS_ORIGIN")
  args+=(--mode "$FORMALYS_SIGNIN_MODE" --owner-email "$FORMALYS_OWNER_EMAIL")
  if [[ -n ${FORMALYS_LISTEN:-} ]]; then
    args+=(--listen "$FORMALYS_LISTEN")
  fi
  if [[ -n ${FORMALYS_MODE:-} ]]; then
    args+=(--listen-mode "$FORMALYS_MODE")
  fi
  case $FORMALYS_SIGNIN_MODE in
    local)
      if [[ -n ${FORMALYS_PASSWORD_FILE:-} ]]; then
        args+=(--password-file "$FORMALYS_PASSWORD_FILE")
      elif [[ ${FORMALYS_SETUP_CODE:-} == 1 ]]; then
        args+=(--setup-code)
      else
        echo "missing setting: password file or setup code" >&2
        exit 1
      fi
      ;;
    access)
      [[ -n ${FORMALYS_ACCESS_ISSUER:-} && -n ${FORMALYS_ACCESS_AUD:-} ]] || {
        echo "missing setting: Access issuer and AUD" >&2
        exit 1
      }
      args+=(--access-issuer "$FORMALYS_ACCESS_ISSUER" --access-aud "$FORMALYS_ACCESS_AUD")
      ;;
    oidc)
      [[ -n ${FORMALYS_OIDC_ISSUER:-} && -n ${FORMALYS_OIDC_CLIENT_ID:-} && -n ${FORMALYS_OIDC_SECRET_FILE:-} ]] || {
        echo "missing setting: OIDC issuer, client ID and secret file" >&2
        exit 1
      }
      args+=(--oidc-issuer "$FORMALYS_OIDC_ISSUER" --oidc-client-id "$FORMALYS_OIDC_CLIENT_ID" --oidc-secret-file "$FORMALYS_OIDC_SECRET_FILE")
      ;;
    *)
      echo "sign-in mode must be local, access or oidc" >&2
      exit 1
      ;;
  esac
  printf '%s\0' "${args[@]}"
}

cmd=${1-serve}

case "$cmd" in
  serve)
    [[ $# -le 1 ]] || usage
    refuse_legacy
    if [[ ! -f $FORMALYS_HOME/instance.json ]]; then
      mapfile -d '' -t args < <(init_args)
      ./formalys-home "${args[@]}"
    fi
    exec ./formalys-home serve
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
  setup-code)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home setup-code
    ;;
  recover-owner)
    [[ $# -eq 2 ]] || usage
    exec ./formalys-home recover-owner "$2"
    ;;
  key-export)
    [[ $# -eq 1 ]] || usage
    exec ./formalys-home key-export
    ;;
  *)
    usage
    ;;
esac
