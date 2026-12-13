#!/usr/bin/env bash
set -Eeuo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=monitor-state.sh
source "$ROOT/scripts/monitor-state.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
chmod 0700 "$tmp"

fixture="$(cat <<'SMART'
ID# ATTRIBUTE_NAME          FLAG     VALUE WORST THRESH TYPE      UPDATED  WHEN_FAILED RAW_VALUE
194 Temperature_Celsius     0x0022   067   050   000    Old_age   Always       -       33 (Min/Max 15/50)
  5 Reallocated_Sector_Ct   0x0033   100   100   005    Pre-fail  Always       -       0
197 Current_Pending_Sector  0x0022   100   100   000    Old_age   Always       -       0
202 Percent_Lifetime_Remain 0x0031   099   099   000    Pre-fail  Offline      -       1
174 Unexpect_Power_Loss_Ct  0x0032   100   100   000    Old_age   Always       -       286
SMART
)"
parsed="$(amethys_parse_smart_attributes <<<"$fixture")"
grep -qx 'Temperature_Celsius 33' <<<"$parsed"
grep -qx 'Reallocated_Sector_Ct 0' <<<"$parsed"
grep -qx 'Percent_Lifetime_Remain 1' <<<"$parsed"
grep -qx 'Unexpect_Power_Loss_Ct 286' <<<"$parsed"
if grep -q 'Min/Max\|SMART' <<<"$parsed"; then
  echo "SMART parser included non-numeric or header data" >&2
  exit 1
fi

[[ "$(amethys_record_restart_state "$tmp" postgres abc123 0)" == baseline ]]
[[ "$(amethys_record_restart_state "$tmp" postgres abc123 0)" == unchanged ]]
[[ "$(amethys_record_restart_state "$tmp" postgres abc123 1)" == increased ]]
[[ "$(amethys_record_restart_state "$tmp" postgres abc123 1)" == unchanged ]]
[[ "$(amethys_record_restart_state "$tmp" postgres def456 0)" == baseline ]]
[[ "$(stat -c '%a' "$tmp/restarts-postgres")" == 600 ]]
if amethys_record_restart_state "$tmp" '../bad' abc123 0 >/dev/null 2>&1; then
  echo "Unsafe service name was accepted" >&2
  exit 1
fi
if amethys_record_restart_state "$tmp" postgres abc123 invalid >/dev/null 2>&1; then
  echo "Invalid restart count was accepted" >&2
  exit 1
fi


# The monitor must probe only its loopback account API endpoint and treat
# non-2xx responses/timeouts as failures. Mock curl so the test is offline.
mock_bin="$tmp/mock-bin"
mkdir -m 0700 "$mock_bin"
cat > "$mock_bin/curl" <<'CURL'
#!/usr/bin/env bash
exit "${AMETHYS_TEST_CURL_EXIT:-0}"
CURL
chmod 0700 "$mock_bin/curl"
PATH="$mock_bin:$PATH" AMETHYS_TEST_CURL_EXIT=0 \
  amethys_check_local_http_ready "http://127.0.0.1:18081/health/ready"
if PATH="$mock_bin:$PATH" AMETHYS_TEST_CURL_EXIT=22 \
  amethys_check_local_http_ready "http://127.0.0.1:18081/health/ready"; then
  echo "Unhealthy account API endpoint was accepted" >&2
  exit 1
fi
if PATH="$mock_bin:$PATH" \
  amethys_check_local_http_ready "https://example.com/health/ready" >/dev/null 2>&1; then
  echo "Remote account health URL was accepted by the local monitor" >&2
  exit 1
fi

echo "SMART parsing, restart-history and local account API health tests passed."
