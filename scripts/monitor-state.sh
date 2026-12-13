#!/usr/bin/env bash
# Helpers shared by the local Amethys monitor and its fixture tests.
set -Eeuo pipefail

amethys_parse_smart_attributes() {
  awk '
    $2 ~ /^(Reallocated_Sector_Ct|Current_Pending_Sector|Offline_Uncorrectable|Current_Pending_ECC_Cnt|Reallocate_NAND_Blk_Cnt|Temperature_Celsius|Airflow_Temperature_Cel|Unexpect_Power_Loss_Ct|Power_On_Hours|Percent_Lifetime_Remain|Reallocated_Event_Count)$/ {
      value = $10
      if (value ~ /^[0-9]+$/) print $2, value
    }
  '
}

# Output: baseline, unchanged, or increased. A changed container ID establishes
# a new baseline instead of misreporting its reset restart counter as a failure.
amethys_record_restart_state() {
  local state_dir="$1" service="$2" container_id="$3" count="$4"
  local state_file previous_id previous_count temporary
  [[ "$service" =~ ^[a-zA-Z0-9_.-]+$ ]] || return 2
  [[ -n "$container_id" && "$count" =~ ^[0-9]+$ ]] || return 2
  [[ -d "$state_dir" && -w "$state_dir" ]] || return 2

  state_file="$state_dir/restarts-$service"
  previous_id=""
  previous_count=""
  if [[ -f "$state_file" ]]; then
    read -r previous_id previous_count < "$state_file" || true
  fi

  if [[ "$previous_id" == "$container_id" && "$previous_count" =~ ^[0-9]+$ ]]; then
    if (( count > previous_count )); then
      printf '%s\n' increased
    else
      printf '%s\n' unchanged
    fi
  else
    printf '%s\n' baseline
  fi

  temporary="$(mktemp "$state_dir/.restarts-${service}.XXXXXX")"
  printf '%s %s\n' "$container_id" "$count" > "$temporary"
  chmod 0600 "$temporary"
  mv -f -- "$temporary" "$state_file"
}

# The host monitor probes only the explicitly published loopback readiness
# endpoint. Refuse remote hosts, HTTPS redirects and arbitrary paths here.
amethys_check_local_http_ready() {
  local url="$1" port
  if [[ ! "$url" =~ ^http://127\\.0\\.0\\.1:([0-9]{1,5})/health/ready$ ]]; then
    return 2
  fi
  port="${BASH_REMATCH[1]}"
  (( 10#$port >= 1 && 10#$port <= 65535 )) || return 2
  curl --noproxy '*' --proto '=http' --fail --silent --show-error \
    --max-time 5 --output /dev/null -- "$url"
}
