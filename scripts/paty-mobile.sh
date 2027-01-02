#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
PORT="${PATY_MOBILE_PORT:-7788}"
SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}" 2>/dev/null || echo "${BASH_SOURCE[0]}")")" && pwd)"
SERVER="${SCRIPT_DIR}/../mobile/server.mjs"
CF_CONFIG="${PATY_CF_CONFIG:-$HOME/.config/paty/cf-home/.cloudflared/config.yml}"
LOG_SERVER="/tmp/paty-mobile-server.log"
LOG_TUNNEL="/tmp/paty-mobile-tunnel.log"

cleanup() {
  [[ -n "${TUNNEL_PID:-}" ]] && kill "$TUNNEL_PID" 2>/dev/null || true
  [[ -n "${SERVER_PID:-}" ]] && kill "$SERVER_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# At login cloudflared can start before DNS is up, and it exits instead of retrying.
keep_tunnel_up() {
  local child=""
  trap '[[ -n "$child" ]] && kill "$child" 2>/dev/null; exit 0' TERM INT
  while true; do
    cloudflared tunnel --config "$CF_CONFIG" --no-autoupdate run >"$LOG_TUNNEL" 2>&1 &
    child=$!
    wait "$child" || true
    sleep 5 &
    child=$!
    wait "$child" || true
  done
}

lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null | xargs -r kill 2>/dev/null || true

node "$SERVER" "$@" >"$LOG_SERVER" 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 30); do
  if grep -q "PATY_MOBILE_PIN" "$LOG_SERVER" 2>/dev/null; then
    break
  fi
  sleep 0.1
done

PIN="$(grep "PATY_MOBILE_PIN" "$LOG_SERVER" | awk '{print $2}' | tail -n 1)"

if [[ -f "$CF_CONFIG" ]]; then
  HOST="$(awk '/hostname:/ {print $3; exit}' "$CF_CONFIG" || true)"
  keep_tunnel_up &
  TUNNEL_PID=$!
  echo "=========================================="
  echo "  PATY MOBILE LIVE (FIXED TUNNEL)"
  [[ -n "$HOST" ]] && echo "  URL: https://${HOST}"
  echo "  PIN: ${PIN}"
  echo "=========================================="
else
  cloudflared tunnel --config /dev/null --url "http://127.0.0.1:${PORT}" --no-autoupdate >"$LOG_TUNNEL" 2>&1 &
  TUNNEL_PID=$!
  URL=""
  for _ in $(seq 1 60); do
    URL="$(grep -oE 'https://[a-z0-9-]+\.trycloudflare\.com' "$LOG_TUNNEL" | head -n 1 || true)"
    if [[ -n "$URL" ]]; then break; fi
    sleep 0.25
  done
  echo "=========================================="
  echo "  PATY MOBILE LIVE"
  echo "  URL: ${URL}"
  echo "  PIN: ${PIN}"
  echo "=========================================="
fi

wait "$SERVER_PID"
