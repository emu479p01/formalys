#!/usr/bin/env bash
# Exercise a packaged Compose kit on a Linux amd64 Docker host.
set -euo pipefail
export LC_ALL=C
P2_NAME=test-compose-live
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$script_dir/test-home-common.sh"

[[ $# == 1 ]] || p2_die "usage: $0 COMPOSE_ARCHIVE"
command -v docker >/dev/null || p2_die "Docker is required for the live Compose test"
docker info >/dev/null || p2_die "Docker engine is unavailable"
docker compose version >/dev/null || p2_die "Docker Compose is required"
[[ $(uname -sm) == "Linux x86_64" ]] || p2_die "a Linux amd64 Docker host is required"

umask 077
work=$(mktemp -d /tmp/formalys-compose-live.XXXXXX)
prefix="formalys-test-$(basename "$work" | cut -d. -f2 | tr '[:upper:]' '[:lower:]')"
image="$prefix:kit"
declare -a projects=()
cleanup() {
  local rc=$?
  for project in "${projects[@]}"; do
    if (( rc != 0 )); then
      docker compose --project-directory "$project" --env-file "$project/.env" \
        -f "$project/compose.yaml" -f "$project/compose.override.yaml" logs --no-color --tail 80 >&2 || true
      docker compose --project-directory "$project" --env-file "$project/.env" \
        -f "$project/compose.yaml" -f "$project/compose.override.yaml" ps --all >&2 || true
    fi
    docker compose --project-directory "$project" --env-file "$project/.env" \
      -f "$project/compose.yaml" -f "$project/compose.override.yaml" down --volumes --remove-orphans >/dev/null 2>&1 || true
  done
  docker image rm "$image" >/dev/null 2>&1 || true
  rm -rf -- "$work"
}
trap cleanup EXIT

mkdir "$work/extract"
tar -xzf "$1" -C "$work/extract"
mapfile -t compose_files < <(find "$work/extract" -type f -name compose.yaml)
[[ ${#compose_files[@]} == 1 ]] || p2_die "packaged kit must have one compose.yaml"
kit=$(dirname "${compose_files[0]}")
password='temporary-test-owner-password'
printf '%s\n' "$password" >"$work/owner-password-test"

compose() {
  docker compose --project-directory "$project" --env-file "$project/.env" \
    -f "$project/compose.yaml" -f "$project/compose.override.yaml" "$@"
}

for credential in password setup; do
  project="$work/$credential"
  mkdir "$project"
  cp -a "$kit/." "$project/"
  port=$(p2_free_port)
  origin="https://formalys.test:$port"
  cat >"$project/.env" <<SETTINGS
FORMALYS_PROJECT=$prefix-$credential
FORMALYS_IMAGE=$image
FORMALYS_INSTANCE=test-$credential
FORMALYS_ENV=DEV
FORMALYS_ORIGIN=$origin
FORMALYS_LISTEN=127.0.0.1:$port
FORMALYS_OWNER_EMAIL=owner@example.test
SETTINGS
  printf 'services: {}\n' >"$project/compose.override.yaml"
  projects+=("$project")
  if [[ $credential == password ]]; then
    compose build formalys
    # update-check and update-fetch reach GitHub over HTTPS from inside the image.
    docker run --rm --entrypoint test "$image" -s /etc/ssl/certs/ca-certificates.crt \
      || p2_die "the image has no CA certificates"
    docker run --rm --user 0 --entrypoint chown -v "$work/owner-password-test:/fixture" "$image" 10001:10001 /fixture
    printf 'FORMALYS_PASSWORD_FILE=/run/test-owner-password\n' >>"$project/.env"
    cat >"$project/compose.override.yaml" <<MOUNT
services:
  formalys:
    volumes:
      - "$work/owner-password-test:/run/test-owner-password:ro"
MOUNT
  else
    printf 'FORMALYS_SETUP_CODE=1\n' >>"$project/.env"
  fi
  compose up -d --no-build --wait --wait-timeout 150 formalys
  compose cp formalys:/data/home/tls/ca.crt "$project/ca.crt"
  p2_curl "$origin" "$project/ca.crt" "$origin/api/health" >/dev/null
  if [[ $credential == setup ]]; then
    compose logs --no-color formalys >"$project/start.log"
    ! grep -qi 'setup code:' "$project/start.log" || p2_die "setup code appeared in Compose logs"
    compose stop formalys
    setup_code=$(compose run --rm --no-deps -T formalys setup-code)
    [[ -n $setup_code ]] || p2_die "private setup-code command produced no code"
    compose up -d --no-build --wait --wait-timeout 150 formalys
    code=$(p2_curl "$origin" "$project/ca.crt" -o /dev/null -w '%{http_code}' \
      -H "Origin: $origin" -H 'Content-Type: application/json' \
      --data "{\"email\":\"owner@example.test\",\"password\":\"$password\",\"code\":\"$setup_code\"}" \
      "$origin/api/setup/complete")
    [[ $code == 200 ]] || p2_die "Compose setup claim failed ($code)"
    p2_secret_scan "$setup_code" "$project/start.log"
  fi

  login() {
    local status
    status=$(p2_curl "$origin" "$project/ca.crt" -c "$project/cookies" -o /dev/null -w '%{http_code}' \
      -H "Origin: $origin" -H 'Content-Type: application/json' \
      --data "{\"email\":\"owner@example.test\",\"password\":\"$password\"}" "$origin/api/login")
    [[ $status == 200 ]] || p2_die "Compose owner sign-in failed ($status)"
    p2_curl "$origin" "$project/ca.crt" -b "$project/cookies" "$origin/api/me" >/dev/null
  }
  login
  compose stop formalys
  sed -i '/^FORMALYS_PASSWORD_FILE=/d; /^FORMALYS_SETUP_CODE=/d' "$project/.env"
  printf 'services: {}\n' >"$project/compose.override.yaml"
  compose up -d --no-build --force-recreate --wait --wait-timeout 150 formalys
  login
  compose stop formalys
  backup=$(compose run --rm --no-deps -T formalys backup | sed -n 's/^backup: .*\///p')
  [[ -n $backup ]] || p2_die "one-off backup did not report a set"
  compose run --rm --no-deps -T formalys verify-backup "$backup"
  p2_pass "Docker Compose $credential provisioning, recreate and offline backup"
done
