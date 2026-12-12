#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

AMETHYS_DIR="${AMETHYS_DIR:-/home/likounsee/Amethys-Launcher}"
ENV_FILE="${AMETHYS_ENV_FILE:-$AMETHYS_DIR/.env}"
COMPOSE_FILE="${AMETHYS_COMPOSE_FILE:-$AMETHYS_DIR/compose.yaml}"
DATA_MOUNT="${AMETHYS_DATA_MOUNT:-/ServerData}"
AGE_IDENTITY="${AMETHYS_AGE_IDENTITY:-/root/amethys-backup/backup-identity.txt}"
BACKUP_DIR="${AMETHYS_BACKUP_DIR:-$DATA_MOUNT/amethys/backups/full}"
MAX_BACKUP_AGE_SECONDS="${AMETHYS_MAX_BACKUP_AGE_SECONDS:-108000}"
WARN_DISK_PERCENT="${AMETHYS_WARN_DISK_PERCENT:-85}"
CRIT_DISK_PERCENT="${AMETHYS_CRIT_DISK_PERCENT:-90}"

status=0
issues=0

log() {
  local level="$1"; shift
  printf '%s amethys-monitor: %s\n' "$level" "$*"
  if command -v logger >/dev/null 2>&1; then
    case "$level" in
      CRITICAL) logger -t amethys-monitor -p user.crit -- "$*" ;;
      WARNING) logger -t amethys-monitor -p user.warning -- "$*" ;;
      INFO) logger -t amethys-monitor -p user.info -- "$*" ;;
    esac
  fi
}

problem() {
  local level="$1"; shift
  issues=$((issues + 1))
  if [[ "$level" == "CRITICAL" ]]; then status=2; elif (( status < 1 )); then status=1; fi
  log "$level" "$*"
}

ok() { log INFO "$*"; }

for required in docker df find stat date mountpoint systemctl awk sort head ufw; do
  if ! command -v "$required" >/dev/null 2>&1; then
    problem CRITICAL "Required command is missing: $required"
    exit "$status"
  fi
done

if [[ ! -d "$AMETHYS_DIR" || ! -r "$ENV_FILE" || ! -r "$COMPOSE_FILE" ]]; then
  problem CRITICAL "Amethys deployment files are unavailable (directory, .env or compose file)."
  exit "$status"
fi

if ! systemctl is-active --quiet docker; then
  problem CRITICAL "Docker daemon is not active."
else
  ok "Docker daemon is active."
fi

env_mode="$(stat -c '%a' "$ENV_FILE")"
if [[ "$env_mode" != "600" ]]; then
  problem CRITICAL ".env permissions are $env_mode (expected 600); secrets may be exposed."
else
  ok ".env permissions are restricted (0600)."
fi

if [[ ! -f "$AGE_IDENTITY" ]]; then
  problem CRITICAL "Age private identity is missing at the configured offline-key path."
else
  identity_mode="$(stat -c '%a' "$AGE_IDENTITY")"
  identity_owner="$(stat -c '%u:%g' "$AGE_IDENTITY")"
  if [[ "$identity_mode" != "600" || "$identity_owner" != "0:0" ]]; then
    problem CRITICAL "Age private identity must be root:root with mode 600 (found $identity_owner mode $identity_mode)."
  else
    ok "Age private identity file permissions and ownership are restricted."
  fi
fi

ufw_status="$(ufw status verbose 2>/dev/null || true)"
if ! grep -q '^Status: activeif ! mountpoint -q "$DATA_MOUNT"; then
  problem CRITICAL "$DATA_MOUNT is not a mounted filesystem; refusing to trust backup-path checks."
else
  ok "$DATA_MOUNT is mounted."
  if [[ ! -d "$BACKUP_DIR" ]]; then
    problem CRITICAL "Full backup directory is missing: $BACKUP_DIR"
  else
    dir_mode="$(stat -c '%a' "$BACKUP_DIR")"
    if [[ "$dir_mode" != "700" ]]; then
      problem WARNING "Backup directory permissions are $dir_mode (expected 700)."
    fi
    latest="$(find "$BACKUP_DIR" -maxdepth 1 -type f -name 'amethys-full-backup-*.tar.gz.age' -printf '%T@ %p\n' | sort -nr | head -n1 || true)"
    if [[ -z "$latest" ]]; then
      problem CRITICAL "No complete encrypted account backup was found."
    else
      latest_epoch="${latest%% *}"
      latest_path="${latest#* }"
      now_epoch="$(date +%s)"
      age_seconds=$((now_epoch - ${latest_epoch%.*}))
      if (( age_seconds < 0 )); then
        problem WARNING "Latest full backup has a future modification time: $(basename "$latest_path")."
      elif (( age_seconds > MAX_BACKUP_AGE_SECONDS )); then
        problem CRITICAL "Latest full backup is stale ($((age_seconds / 3600))h old): $(basename "$latest_path")."
      else
        mode="$(stat -c '%a' "$latest_path")"
        if [[ "$mode" != "600" ]]; then
          problem WARNING "Latest full backup permissions are $mode (expected 600)."
        fi
        ok "Latest full backup is fresh ($((age_seconds / 3600))h old): $(basename "$latest_path")."
      fi
    fi
  fi
fi

check_disk() {
  local path="$1" label="$2" usage
  usage="$(df -P "$path" | awk 'NR == 2 {gsub(/%/, "", $5); print $5}')"
  if [[ ! "$usage" =~ ^[0-9]+$ ]]; then
    problem CRITICAL "Could not read disk usage for $label ($path)."
  elif (( usage >= CRIT_DISK_PERCENT )); then
    problem CRITICAL "$label disk usage is ${usage}% (critical threshold ${CRIT_DISK_PERCENT}%)."
  elif (( usage >= WARN_DISK_PERCENT )); then
    problem WARNING "$label disk usage is ${usage}% (warning threshold ${WARN_DISK_PERCENT}%)."
  else
    ok "$label disk usage is ${usage}%."
  fi
}
check_disk / root
if mountpoint -q "$DATA_MOUNT"; then check_disk "$DATA_MOUNT" "ServerData"; fi

compose=(docker compose --env-file "$ENV_FILE" -f "$COMPOSE_FILE")
check_container() {
  local service="$1" expected_health="$2" id state health
  if ! id="$("${compose[@]}" ps -q "$service" 2>/dev/null | head -n1)"; then
    problem CRITICAL "Could not query Compose service $service."
    return
  fi
  if [[ -z "$id" ]]; then
    problem CRITICAL "Required Compose service $service has no container."
    return
  fi
  if ! read -r state health < <(docker inspect --format '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$id" 2>/dev/null); then
    problem CRITICAL "Could not inspect container for $service."
    return
  fi
  if [[ "$state" != "running" ]]; then
    problem CRITICAL "Compose service $service is $state (expected running)."
  elif [[ "$expected_health" == "healthy" && "$health" != "healthy" ]]; then
    problem CRITICAL "Compose service $service health is $health (expected healthy)."
  else
    ok "Compose service $service is running${expected_health:+ (health: $health)}."
  fi
}
check_container postgres healthy
check_container postgres-backup ""
check_container account-backup ""

if (( status == 0 )); then
  ok "All local Amethys monitoring checks passed."
elif (( status == 1 )); then
  log WARNING "$issues monitoring issue(s) detected."
else
  log CRITICAL "$issues monitoring issue(s) detected."
fi
exit "$status"
 <<<"$ufw_status"; then
  problem CRITICAL "UFW firewall is not active."
elif ! grep -q 'Default: deny (incoming)' <<<"$ufw_status"; then
  problem CRITICAL "UFW default incoming policy is not deny."
else
  ok "UFW is active with default incoming traffic denied."
fi

if ! mountpoint -q "$DATA_MOUNT"; then
  problem CRITICAL "$DATA_MOUNT is not a mounted filesystem; refusing to trust backup-path checks."
else
  ok "$DATA_MOUNT is mounted."
  if [[ ! -d "$BACKUP_DIR" ]]; then
    problem CRITICAL "Full backup directory is missing: $BACKUP_DIR"
  else
    dir_mode="$(stat -c '%a' "$BACKUP_DIR")"
    if [[ "$dir_mode" != "700" ]]; then
      problem WARNING "Backup directory permissions are $dir_mode (expected 700)."
    fi
    latest="$(find "$BACKUP_DIR" -maxdepth 1 -type f -name 'amethys-full-backup-*.tar.gz.age' -printf '%T@ %p\n' | sort -nr | head -n1 || true)"
    if [[ -z "$latest" ]]; then
      problem CRITICAL "No complete encrypted account backup was found."
    else
      latest_epoch="${latest%% *}"
      latest_path="${latest#* }"
      now_epoch="$(date +%s)"
      age_seconds=$((now_epoch - ${latest_epoch%.*}))
      if (( age_seconds < 0 )); then
        problem WARNING "Latest full backup has a future modification time: $(basename "$latest_path")."
      elif (( age_seconds > MAX_BACKUP_AGE_SECONDS )); then
        problem CRITICAL "Latest full backup is stale ($((age_seconds / 3600))h old): $(basename "$latest_path")."
      else
        mode="$(stat -c '%a' "$latest_path")"
        if [[ "$mode" != "600" ]]; then
          problem WARNING "Latest full backup permissions are $mode (expected 600)."
        fi
        ok "Latest full backup is fresh ($((age_seconds / 3600))h old): $(basename "$latest_path")."
      fi
    fi
  fi
fi

check_disk() {
  local path="$1" label="$2" usage
  usage="$(df -P "$path" | awk 'NR == 2 {gsub(/%/, "", $5); print $5}')"
  if [[ ! "$usage" =~ ^[0-9]+$ ]]; then
    problem CRITICAL "Could not read disk usage for $label ($path)."
  elif (( usage >= CRIT_DISK_PERCENT )); then
    problem CRITICAL "$label disk usage is ${usage}% (critical threshold ${CRIT_DISK_PERCENT}%)."
  elif (( usage >= WARN_DISK_PERCENT )); then
    problem WARNING "$label disk usage is ${usage}% (warning threshold ${WARN_DISK_PERCENT}%)."
  else
    ok "$label disk usage is ${usage}%."
  fi
}
check_disk / root
if mountpoint -q "$DATA_MOUNT"; then check_disk "$DATA_MOUNT" "ServerData"; fi

compose=(docker compose --env-file "$ENV_FILE" -f "$COMPOSE_FILE")
check_container() {
  local service="$1" expected_health="$2" id state health
  if ! id="$("${compose[@]}" ps -q "$service" 2>/dev/null | head -n1)"; then
    problem CRITICAL "Could not query Compose service $service."
    return
  fi
  if [[ -z "$id" ]]; then
    problem CRITICAL "Required Compose service $service has no container."
    return
  fi
  if ! read -r state health < <(docker inspect --format '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$id" 2>/dev/null); then
    problem CRITICAL "Could not inspect container for $service."
    return
  fi
  if [[ "$state" != "running" ]]; then
    problem CRITICAL "Compose service $service is $state (expected running)."
  elif [[ "$expected_health" == "healthy" && "$health" != "healthy" ]]; then
    problem CRITICAL "Compose service $service health is $health (expected healthy)."
  else
    ok "Compose service $service is running${expected_health:+ (health: $health)}."
  fi
}
check_container postgres healthy
check_container postgres-backup ""
check_container account-backup ""

if (( status == 0 )); then
  ok "All local Amethys monitoring checks passed."
elif (( status == 1 )); then
  log WARNING "$issues monitoring issue(s) detected."
else
  log CRITICAL "$issues monitoring issue(s) detected."
fi
exit "$status"
