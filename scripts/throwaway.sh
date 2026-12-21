#!/usr/bin/env bash
# A throwaway Home Assistant and Mosquitto in containers, for the ignored real-world tests and the
# conformance recorder. Both listen on 127.0.0.1 only.
#
#   bash scripts/throwaway.sh up      start both, onboard Home Assistant, make a token, add the MQTT
#                                     integration, and print the variables the tests read
#   bash scripts/throwaway.sh env     print those variables again
#   bash scripts/throwaway.sh down    remove the containers, the network and the files
#
# Settings, from the environment:
#   CRABODE_HA_VERSION        Home Assistant image tag (default below)
#   CRABODE_THROWAWAY_NAME    prefix of the container and network names; must contain "test"
#   CRABODE_HA_PORT           Home Assistant's port on 127.0.0.1 (default 28123)
#   CRABODE_MQTT_PORT         Mosquitto's port on 127.0.0.1 (default 28883)
#   CRABODE_THROWAWAY_DIR     where the config, the token and the password are kept
#   CRABODE_CONTAINER_ENGINE  podman or docker (default: podman when it is there)
#
# Needs bash, curl, cargo and podman or docker.
set -euo pipefail
export MSYS_NO_PATHCONV=1

HA_VERSION="${CRABODE_HA_VERSION:-2026.12.2}"
HA_IMAGE="ghcr.io/home-assistant/home-assistant:${HA_VERSION}"
MQTT_IMAGE="docker.io/library/eclipse-mosquitto:2"
NAME="${CRABODE_THROWAWAY_NAME:-crabode-test}"
HA_PORT="${CRABODE_HA_PORT:-28123}"
MQTT_PORT="${CRABODE_MQTT_PORT:-28883}"
DIR="${CRABODE_THROWAWAY_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/crabode-throwaway/$NAME}"
HA="$NAME-ha"
BROKER="$NAME-broker"
NETWORK="$NAME-net"
BASE="http://127.0.0.1:$HA_PORT"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -n "${CRABODE_CONTAINER_ENGINE:-}" ]]; then
  ENGINE="$CRABODE_CONTAINER_ENGINE"
elif command -v podman >/dev/null 2>&1; then
  ENGINE=podman
else
  ENGINE=docker
fi

die() {
  echo "throwaway: $*" >&2
  exit 1
}

[[ "$NAME" == *test* ]] || die "CRABODE_THROWAWAY_NAME must contain \"test\""
[[ "$HA_PORT" != 8123 && "$MQTT_PORT" != 1883 ]] || die "ports 8123 and 1883 are refused"

host_path() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else printf '%s' "$1"; fi
}

json_field() {
  sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" | head -n 1
}

secret() {
  local value=""
  while [[ ${#value} -lt 24 ]]; do
    value+="$(head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')"
  done
  printf '%s' "${value:0:24}"
}

write_secret() {
  (umask 077 && printf '%s' "$2" >"$1")
}

try_post() {
  local path="$1" type="$2" body="$3" token="${4:-}" answer
  local args=(-sS -X POST -H "Content-Type: $type" --data-binary @- -w '\n%{http_code}')
  [[ -n "$token" ]] && args+=(-H "Authorization: Bearer $token")
  answer="$(printf '%s' "$body" | curl "${args[@]}" "$BASE$path")" || die "POST $path failed"
  STATUS="${answer##*$'\n'}"
  REPLY="${answer%$'\n'*}"
}

post() {
  try_post "$@"
  [[ "$STATUS" -lt 400 ]] || die "POST $1: HTTP $STATUS ${REPLY:0:300}"
  printf '%s' "$REPLY"
}

urlencode() {
  local text="$1" out="" char i
  for ((i = 0; i < ${#text}; i++)); do
    char="${text:i:1}"
    case "$char" in
      [A-Za-z0-9.~_-]) out+="$char" ;;
      *) out+="$(printf '%%%02X' "'$char")" ;;
    esac
  done
  printf '%s' "$out"
}

print_env() {
  [[ -f "$DIR/token" ]] || die "not set up: run \`up\` first"
  cat <<EOF
export CRABODE_TEST_HA_URL=$BASE
export CRABODE_TEST_HA_TOKEN_FILE=$(host_path "$DIR/token")
export CRABODE_TEST_HA_CONTAINER=$HA
export CRABODE_TEST_PODMAN=$ENGINE
export CRABODE_TEST_MQTT_BROKER=127.0.0.1:$MQTT_PORT
export CRABODE_TEST_MQTT_USER=tester
export CRABODE_TEST_MQTT_PASSWORD=$(cat "$DIR/mqtt-password")
EOF
}

wait_for_home_assistant() {
  local deadline=$((SECONDS + ${CRABODE_HA_WAIT:-600}))
  until [[ "$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 "$BASE/api/onboarding" || true)" == 200 ]]; do
    if ((SECONDS > deadline)); then
      "$ENGINE" logs --tail 50 "$HA" >&2 || true
      die "Home Assistant did not answer in time"
    fi
    sleep 3
  done
}

onboard() {
  local client="$BASE/" password code tokens access long_lived
  password="$(secret)"
  code="$(post /api/onboarding/users application/json \
    "{\"client_id\":\"$client\",\"name\":\"Test\",\"username\":\"test\",\"password\":\"$password\",\"language\":\"en\"}" |
    json_field auth_code)"
  [[ -n "$code" ]] || die "onboarding gave no auth_code"
  tokens="$(post /auth/token application/x-www-form-urlencoded \
    "grant_type=authorization_code&code=$(urlencode "$code")&client_id=$(urlencode "$client")")"
  access="$(printf '%s' "$tokens" | json_field access_token)"
  [[ -n "$access" ]] || die "no access token"
  post /api/onboarding/core_config application/json '{}' "$access" >/dev/null
  post /api/onboarding/analytics application/json '{}' "$access" >/dev/null
  post /api/onboarding/integration application/json \
    "{\"client_id\":\"$client\",\"redirect_uri\":\"$client\"}" "$access" >/dev/null
  long_lived="$(printf '%s' "$access" |
    (cd "$ROOT" && cargo run -q -p crabode-client --example long_lived_token -- "$BASE"))"
  [[ -n "$long_lived" ]] || die "no long-lived token"
  write_secret "$DIR/token" "$long_lived"
}

add_mqtt() {
  local token password flow id path broker
  token="$(cat "$DIR/token")"
  password="$(cat "$DIR/mqtt-password")"
  flow="$(post /api/config/config_entries/flow application/json \
    '{"handler":"mqtt","show_advanced_options":false}' "$token")"
  id="$(printf '%s' "$flow" | json_field flow_id)"
  if [[ "$flow" == *'"type":"menu"'* ]]; then
    flow="$(post "/api/config/config_entries/flow/$id" application/json '{"next_step_id":"broker"}' "$token")"
    id="$(printf '%s' "$flow" | json_field flow_id)"
  fi
  path="/api/config/config_entries/flow/$id"
  broker="\"broker\":\"$BROKER\",\"port\":1883,\"username\":\"tester\",\"password\":\"$password\""
  try_post "$path" application/json \
    "{$broker,\"protocol\":\"3.1.1\",\"other_settings\":{\"set_client_cert\":false,\"set_ca_cert\":\"off\"}}" "$token"
  if [[ "$STATUS" == 400 && "$REPLY" == *"extra keys not allowed"* ]]; then
    try_post "$path" application/json "{$broker}" "$token"
  fi
  [[ "$STATUS" -lt 400 && "$REPLY" == *'"type":"create_entry"'* ]] ||
    die "the MQTT integration was not added: HTTP $STATUS ${REPLY:0:300}"
}

up() {
  if "$ENGINE" ps -a --format '{{.Names}}' | grep -qx -e "$HA" -e "$BROKER"; then
    die "already there: \`env\` prints the variables, \`down\` removes it"
  fi
  mkdir -p "$DIR/config" "$DIR/broker"
  chmod 700 "$DIR" 2>/dev/null || true
  write_secret "$DIR/mqtt-password" "$(secret)"
  cat >"$DIR/config/configuration.yaml" <<'EOF'
homeassistant:
  name: Test
  latitude: 0
  longitude: 0
  elevation: 0
  unit_system: metric
  currency: EUR
  time_zone: UTC
frontend:
config:
api:
websocket_api:
webhook:
conversation:
input_boolean:
  test_flag:
    name: Test flag
counter:
  test_counter:
    name: Test counter
    initial: 3
    step: 2
    minimum: 0
    maximum: 10
input_datetime:
  test_both:
    name: Test both
    has_date: true
    has_time: true
  test_time:
    name: Test time
    has_time: true
schedule:
  test_schedule:
    name: Test schedule
    monday: &all_day [{from: "00:00:00", to: "24:00:00", data: {volume: low}}]
    tuesday: *all_day
    wednesday: *all_day
    thursday: *all_day
    friday: *all_day
    saturday: *all_day
    sunday: *all_day
zone:
  - name: Test zone
    latitude: 1
    longitude: 1
    radius: 1000
template:
  - weather:
      - name: Test weather
        condition_template: "rainy"
        temperature_template: "{{ 4.5 }}"
        humidity_template: "{{ 80 }}"
        forecast_daily_template: >-
          {{ [{'datetime': '2030-01-02T00:00:00+00:00', 'condition': 'snowy',
          'temperature': 1.5, 'templow': -2.0, 'precipitation': 3.2,
          'precipitation_probability': 70}] }}
EOF
  cat >"$DIR/broker/mosquitto.conf" <<'EOF'
listener 1883
allow_anonymous false
password_file /mosquitto/config/passwd
persistence false
log_dest stdout
EOF
  local dir limits=()
  dir="$(host_path "$DIR")"
  if [[ "$(uname -s)" == Linux ]]; then
    limits=(--memory 1g)
  fi
  "$ENGINE" network create "$NETWORK" >/dev/null
  PW="$(cat "$DIR/mqtt-password")" "$ENGINE" run --rm -e PW -v "$dir/broker:/mosquitto/config:Z" "$MQTT_IMAGE" \
    sh -c 'mosquitto_passwd -c -b /mosquitto/config/passwd tester "$PW" && chmod 644 /mosquitto/config/passwd' \
    >/dev/null 2>&1
  "$ENGINE" run -d --name "$BROKER" --network "$NETWORK" -p "127.0.0.1:$MQTT_PORT:1883" \
    -v "$dir/broker:/mosquitto/config:Z" "$MQTT_IMAGE" >/dev/null
  "$ENGINE" run -d --name "$HA" --network "$NETWORK" "${limits[@]}" -p "127.0.0.1:$HA_PORT:8123" \
    -v "$dir/config:/config:Z" -e TZ=UTC "$HA_IMAGE" >/dev/null
  echo "started Home Assistant $HA_VERSION; waiting for it" >&2
  wait_for_home_assistant
  onboard
  add_mqtt
  echo "ready" >&2
  print_env
}

down() {
  "$ENGINE" rm -f -t 10 "$HA" "$BROKER" >/dev/null 2>&1 || true
  "$ENGINE" network rm "$NETWORK" >/dev/null 2>&1 || true
  if [[ -d "$DIR" ]]; then
    "$ENGINE" run --rm -v "$(host_path "$DIR"):/work:Z" "$MQTT_IMAGE" \
      sh -c 'rm -rf /work/config /work/broker' >/dev/null 2>&1 || true
    rm -rf "$DIR"
  fi
  echo "removed" >&2
}

case "${1:-}" in
  up) up ;;
  env) print_env ;;
  down) down ;;
  *) die "usage: $0 up|env|down" ;;
esac
