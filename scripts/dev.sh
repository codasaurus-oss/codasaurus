#!/usr/bin/env bash
# Local dev: datastores in Docker, app and SPA from this working tree.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ENV_FILE=.env.dev
COMPOSE=(docker compose --env-file "$ENV_FILE" -f docker-compose.yml -f scripts/compose.dev.yaml)
PID_FILE="${TMPDIR:-/tmp}/codasaurus-dev-backend.pid"
LOG_FILE="${TMPDIR:-/tmp}/codasaurus-dev-backend.log"

env_value() {
  local file="$1" key="$2" line value
  line=$(grep -m1 "^${key}=" "$file" 2>/dev/null || true)
  [[ -n "$line" ]] || return 0
  value="${line#*=}"
  if [[ "$value" == \"*\" || "$value" == \'*\' ]]; then
    value="${value:1:${#value}-2}"
  fi
  printf '%s' "$value"
}
get_env() { env_value "$ENV_FILE" "$1"; }

set_env() {
  local key="$1" value="$2" line="${1}=${2}"
  if grep -q "^${key}=" "$ENV_FILE"; then
    awk -v key="$key" -v line="$line" '
      index($0, key "=") == 1 { print line; next }
      { print }
    ' "$ENV_FILE" > "${ENV_FILE}.tmp"
    mv "${ENV_FILE}.tmp" "$ENV_FILE"
  else
    printf '%s\n' "$line" >> "$ENV_FILE"
  fi
}

ensure_env() {
  [[ -f "$ENV_FILE" ]] || cp .env.example "$ENV_FILE"
  chmod 600 "$ENV_FILE"
  set_env PUBLIC_URL http://localhost:3000
  set_env CODASAURUS_ALLOW_PASSWORD_LOGIN 1
  set_env CODASAURUS_INSECURE_COOKIES 1
  set_env POSTGRES_PORT 5432
  set_env REDIS_PORT 6379
  set_env LITELLM_PORT 4000

  # Placeholders only: fill them in .env.dev; load_env exports them to the app.
  [[ -n "$(get_env GITHUB_OAUTH_CLIENT_ID)" ]] || set_env GITHUB_OAUTH_CLIENT_ID ""
  [[ -n "$(get_env GITHUB_OAUTH_CLIENT_SECRET)" ]] || set_env GITHUB_OAUTH_CLIENT_SECRET ""

  # Reuse credentials of an existing local stack; generate only when missing.
  local key value
  for key in POSTGRES_PASSWORD LITELLM_MASTER_KEY LITELLM_SALT_KEY \
             CODASAURUS_BOOTSTRAP_SECRET; do
    value=$(env_value .env "$key")
    [[ -n "$value" ]] || value=$(get_env "$key")
    [[ -n "$value" ]] || value=$(openssl rand -hex 32)
    set_env "$key" "$value"
  done
  # Compose does not expand ${...} inside .env values; keep the gateway DSN in sync.
  set_env LITELLM_DATABASE_URL "postgresql://codasaurus:$(get_env POSTGRES_PASSWORD)@postgres:5432/litellm"
}

load_env() {
  local line key value
  while IFS= read -r line || [[ -n "$line" ]]; do
    [[ -z "$line" || "$line" == \#* ]] && continue
    key="${line%%=*}"
    value="${line#*=}"
    if [[ "$value" == \"*\" || "$value" == \'*\' ]]; then
      value="${value:1:${#value}-2}"
    fi
    export "$key=$value"
  done < "$ENV_FILE"
}

host_env() {
  load_env
  export DATABASE_URL="postgres://codasaurus:$(get_env POSTGRES_PASSWORD)@127.0.0.1:$(get_env POSTGRES_PORT)/codasaurus"
  export REDIS_URL="redis://127.0.0.1:$(get_env REDIS_PORT)"
  export CODASAURUS_BASE_URL="http://127.0.0.1:$(get_env LITELLM_PORT)/v1"
}

stop_backend() {
  [[ -f "$PID_FILE" ]] || return 0
  local pid child i
  read -r pid < "$PID_FILE" || true
  rm -f "$PID_FILE"
  [[ -n "${pid:-}" ]] || return 0
  child=$(pgrep -P "$pid" 2>/dev/null | tr '\n' ' ' || true)
  kill -TERM "$pid" $child 2>/dev/null || true
  for i in 1 2 3 4 5 6 7 8 9 10; do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.2
  done
  kill -KILL "$pid" $child 2>/dev/null || true
}

start_services() {
  ensure_env
  "${COMPOSE[@]}" up -d postgres redis litellm-migrate litellm

  local i ready=0
  for i in $(seq 1 60); do
    if PGPASSWORD="$(get_env POSTGRES_PASSWORD)" psql -h 127.0.0.1 -p "$(get_env POSTGRES_PORT)" \
        -U codasaurus -d codasaurus -c 'select 1' >/dev/null 2>&1; then
      ready=1; break
    fi
    sleep 1
  done
  (( ready )) || { echo "postgres did not become reachable" >&2; return 1; }
  echo "postgres ready on 127.0.0.1:$(get_env POSTGRES_PORT)"

  ready=0
  for i in $(seq 1 90); do
    if curl -fsS "http://127.0.0.1:$(get_env LITELLM_PORT)/health/readiness" >/dev/null 2>&1; then
      ready=1; break
    fi
    sleep 1
  done
  (( ready )) || { echo "litellm did not become reachable" >&2; return 1; }
  echo "litellm ready on 127.0.0.1:$(get_env LITELLM_PORT)"
}

build_frontend() {
  echo "Building frontend from codasaurus-frontend ..."
  (cd codasaurus-frontend && npm ci --silent && npm run build)
  echo "Frontend dist is current"
}

start_backend_bg() {
  stop_backend
  ensure_env; host_env
  : > "$LOG_FILE"
  cargo run -- serve --port 3000 >>"$LOG_FILE" 2>&1 &
  local pid=$!
  echo "$pid" > "$PID_FILE"
  echo "Backend starting (cargo pid $pid); log: $LOG_FILE"
}

start_backend_fg() {
  stop_backend
  host_env
  cargo run -- serve --port 3000 &
  local pid=$!
  echo "$pid" > "$PID_FILE"
  trap 'stop_backend' EXIT
  wait "$pid"
}

down() {
  stop_backend
  [[ -f "$ENV_FILE" ]] || return 0
  "${COMPOSE[@]}" down
  echo "Docker services stopped; data volumes kept."
}

case "${1:-}" in
  --env)       ensure_env; echo "$ENV_FILE" ;;
  --services)  start_services ;;
  --frontend)  build_frontend ;;
  --backend)   ensure_env; start_backend_bg ;;
  --stop-backend) stop_backend ;;
  --down)      down ;;
  "")          start_services && build_frontend && start_backend_fg ;;
  *)           echo "usage: $0 [--down|--services|--frontend|--backend|--stop-backend|--env]" >&2; exit 2 ;;
esac
