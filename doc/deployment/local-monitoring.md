# Local Amethys monitoring

The initial deployment uses local monitoring only. No external monitoring
service, cloud storage, Google Drive, webhook or remote upload is configured.

## Checks performed

`scripts/monitor-server.sh` verifies and sources the tested helper library `scripts/monitor-state.sh`:

- Docker daemon is active;
- SMART overall health and available ATA attributes are checked for physical disks backing `/` and `/ServerData` (reallocated, pending and uncorrectable sectors; temperature warnings/critical thresholds; requires `smartmontools`);
- `/ServerData` is actually mounted before inspecting backup storage;
- the full encrypted account-backup directory exists and has restrictive
  permissions;
- a complete encrypted account backup exists and is no older than 30 hours
  (default daily schedule plus grace period);
- root and `/ServerData` filesystem usage stay below warning/critical
  thresholds (85% / 90% by default);
- PostgreSQL is running and reports Docker health as healthy;
- both backup workers are running and their restart policies are configured for automatic recovery;\n- unexpected host reboots are detected by comparing the kernel boot ID between runs;\n- non-zero container restart counts are surfaced as warnings.

A separate daily `amethys-backup-verify.timer` decrypts the newest full account archive with the root-only age identity and streams it through gzip/tar validation. It confirms the archive contains both `manifest.txt` and `database.dump`; it does not extract data or modify the production database.

Results are written to the system journal under `amethys-monitor`. A critical
check exits non-zero, so systemd records a failed monitoring run. The monitor
never prints environment values or secrets.

## Install on the server

After pulling the repository update:

```sh
sudo apt-get install --yes age smartmontools curl
sudo install -o root -g root -m 0750 scripts/monitor-server.sh /usr/local/sbin/amethys-monitor
sudo install -o root -g root -m 0750 scripts/verify-account-backup.sh /usr/local/sbin/amethys-backup-verify
sudo install -o root -g root -m 0644 infra/systemd/amethys-monitor.service /etc/systemd/system/amethys-monitor.service
sudo install -o root -g root -m 0644 infra/systemd/amethys-monitor.timer /etc/systemd/system/amethys-monitor.timer
sudo install -o root -g root -m 0644 infra/systemd/amethys-backup-verify.service /etc/systemd/system/amethys-backup-verify.service
sudo install -o root -g root -m 0644 infra/systemd/amethys-backup-verify.timer /etc/systemd/system/amethys-backup-verify.timer
sudo systemctl daemon-reload
sudo systemctl enable --now amethys-monitor.timer amethys-backup-verify.timer
sudo systemctl start amethys-monitor.service amethys-backup-verify.service
```

The service defaults to `/home/likounsee/Amethys-Launcher`, matching the
current server layout. Override it with a systemd drop-in if the repository is
moved; do not put secrets in the drop-in.

## Inspect status

```sh
systemctl status amethys-monitor.timer amethys-backup-verify.timer --no-pager
systemctl list-timers amethys-monitor.timer amethys-backup-verify.timer --no-pager
sudo journalctl -u amethys-monitor.service -n 40 --no-pager
sudo journalctl -u amethys-backup-verify.service -n 40 --no-pager
sudo journalctl -t amethys-monitor -n 40 --no-pager
```

The account API health probe is restricted to the loopback HTTP endpoint and
uses a five-second timeout. It confirms the service and PostgreSQL readiness
from the server host; it does not prove that the API is reachable from another
computer or from the public internet.

Thresholds can be overridden with systemd service environment variables:
`AMETHYS_MAX_BACKUP_AGE_SECONDS`, `AMETHYS_WARN_DISK_PERCENT`, and
`AMETHYS_CRIT_DISK_PERCENT`. Keep the critical threshold above the warning
threshold and below 100%.

## Operational boundary

This is local detection, not remote alerting: it records failures on the
server. If the machine loses power, its disk fails, or the host is offline,
local logs cannot notify an operator. Remote notification and offload remain
future infrastructure experiments, not launch dependencies.

The monitor and verifier do not replace isolated restore drills, PostgreSQL restore validation, OS security updates, secret rotation, or firewall review. SMART health checks report device health but do not replace a tested backup strategy.
