#!/usr/bin/env bash
set -Eeuo pipefail

ROOT="${HOME}/Amethys-Launcher"
cd "$ROOT"
[[ -f compose.yaml && -f compose.local.yaml && -f .env ]] || {
  echo "Lance ce script depuis une installation Amethys-Launcher avec .env." >&2
  exit 1
}

for key in ACCOUNT_RUNTIME_PASSWORD ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID ACCOUNT_LOGIN_RATE_LIMIT_KEYS MFA_TOTP_KEYS MFA_TOTP_ACTIVE_KEY_VERSION ACCOUNT_MAIL_ENCRYPTION_KEYS ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION; do
  grep -qE "^${key}=.+" .env || { echo "Variable absente/vide: $key" >&2; exit 1; }
done

backup=".amethys/local-dev-backups/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$backup"
cp -a compose.local.yaml apps/account-server/Cargo.toml "$backup/"
[[ ! -f .gitignore ]] || cp -a .gitignore "$backup/"
echo "Sauvegarde: $backup"

grep -qxF '/.dev/' .gitignore 2>/dev/null || printf '\n# Local development CA and keys\n/.dev/\n' >> .gitignore
mkdir -p .dev/certs
chmod 700 .dev .dev/certs

if [[ ! -s .dev/certs/ca.key || ! -s .dev/certs/ca.crt ]]; then
  openssl genrsa -out .dev/certs/ca.key 4096
  openssl req -x509 -new -sha256 -days 3650 -key .dev/certs/ca.key \
    -out .dev/certs/ca.crt -subj "/CN=Amethys Local Development CA"
  chmod 600 .dev/certs/ca.key
  chmod 644 .dev/certs/ca.crt
fi

if [[ ! -s .dev/certs/server.key || ! -s .dev/certs/server.crt ]]; then
  openssl genrsa -out .dev/certs/server.key 3072
  openssl req -new -sha256 -key .dev/certs/server.key \
    -out .dev/certs/server.csr -subj "/CN=accounts.amethys.test"
  cat > .dev/certs/server.ext <<'CERT'
basicConstraints=CA:FALSE
keyUsage=digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:accounts.amethys.test,DNS:mailpit
CERT
  openssl x509 -req -sha256 -days 825 -in .dev/certs/server.csr \
    -CA .dev/certs/ca.crt -CAkey .dev/certs/ca.key -CAcreateserial \
    -out .dev/certs/server.crt -extfile .dev/certs/server.ext
  chmod 600 .dev/certs/server.key
  chmod 644 .dev/certs/server.crt
  rm -f .dev/certs/server.csr .dev/certs/server.ext .dev/certs/ca.srl
fi

# Lettre 0.11: use native OS trust roots so the local CA is honored by Rustls.
python3 - <<'PY'
from pathlib import Path
p = Path("apps/account-server/Cargo.toml")
s = p.read_text()
old = 'lettre = { version = "0.11", default-features = false, features = ["builder", "smtp-transport", "tokio1", "tokio1-rustls-tls"] }'
new = 'lettre = { version = "0.11", default-features = false, features = ["builder", "smtp-transport", "tokio1", "tokio1-rustls", "ring", "rustls-native-certs"] }'
if old in s:
    p.write_text(s.replace(old, new))
elif new not in s:
    raise SystemExit("La dépendance lettre a changé; arrêt sans modification.")
PY

cat > Dockerfile.account-server.local <<'DOCKER'
FROM amethys-account-server:local
USER root
COPY .dev/certs/ca.crt /usr/local/share/ca-certificates/amethys-local-dev-ca.crt
RUN update-ca-certificates
USER 10001:10001
DOCKER

cat > infra/caddy/Caddyfile.local <<'CADDY'
{
    admin off
}
accounts.amethys.test {
    tls /certs/server.crt /certs/server.key
    encode zstd gzip
    header {
        X-Content-Type-Options "nosniff"
        Referrer-Policy "no-referrer"
        -Server
    }
    root * /srv
    @proof_pages path /verify-email.html /reset-password.html
    header @proof_pages Cache-Control "no-store"
    handle /api/* {
        reverse_proxy account-server-local:8081 {
            header_up X-Forwarded-For {remote_host}
            header_up X-Real-IP {remote_host}
            header_up -Forwarded
        }
    }
    handle /health/* {
        reverse_proxy account-server-local:8081
    }
    handle {
        try_files {path} {path}/
        file_server
    }
}
CADDY

cat > compose.local.yaml <<'COMPOSE'
name: amethys-local
services:
  account-server-local:
    image: amethys-account-server:dev-local
    build:
      context: .
      dockerfile: Dockerfile.account-server.local
    container_name: amethys-account-server-local
    restart: unless-stopped
    environment:
      DATABASE_URL: postgres://account_runtime:${ACCOUNT_RUNTIME_PASSWORD}@postgres:5432/amethys
      ACCOUNT_SERVER_BIND: 0.0.0.0:8081
      ACCOUNT_DATABASE_MAX_CONNECTIONS: ${ACCOUNT_DATABASE_MAX_CONNECTIONS:-10}
      ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID: ${ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID:?}
      ACCOUNT_LOGIN_RATE_LIMIT_KEYS: ${ACCOUNT_LOGIN_RATE_LIMIT_KEYS:?}
      ACCOUNT_LOGIN_EMAIL_LIMIT: ${ACCOUNT_LOGIN_EMAIL_LIMIT:-8}
      ACCOUNT_LOGIN_IP_LIMIT: "60"
      ACCOUNT_KEY_PROVIDER: environment
      MFA_TOTP_KEYS: ${MFA_TOTP_KEYS:?}
      MFA_TOTP_ACTIVE_KEY_VERSION: ${MFA_TOTP_ACTIVE_KEY_VERSION:?}
      ACCOUNT_MAIL_ENCRYPTION_KEYS: ${ACCOUNT_MAIL_ENCRYPTION_KEYS:?}
      ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION: ${ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION:?}
      ACCOUNT_SMTP_HOST: mailpit
      ACCOUNT_SMTP_PORT: "1025"
      ACCOUNT_SMTP_USERNAME: amethys-dev
      ACCOUNT_SMTP_PASSWORD: local-dev-only
      ACCOUNT_SMTP_FROM: "Amethys Dev <no-reply@amethys.test>"
      ACCOUNT_PUBLIC_BASE_URL: https://accounts.amethys.test
      WEBAUTHN_RP_ID: accounts.amethys.test
      WEBAUTHN_RP_ORIGIN: https://accounts.amethys.test
      WEBAUTHN_RP_NAME: Amethys Dev
      ACCOUNT_PROFILE_ASSET_DIR: /app/data/profile-assets
    volumes:
      - /ServerData/amethys/user-data/profile-assets:/app/data/profile-assets
    networks: [database, web]
    depends_on:
      mailpit:
        condition: service_started
    read_only: true
    tmpfs:
      - /tmp:rw,noexec,nosuid,size=16m
    cap_drop: [ALL]
    security_opt: [no-new-privileges:true]
    logging:
      driver: json-file
      options: {max-size: "10m", max-file: "3"}

  mailpit:
    image: axllent/mailpit:latest
    container_name: amethys-mailpit
    restart: unless-stopped
    environment:
      MP_SMTP_BIND_ADDR: 0.0.0.0:1025
      MP_UI_BIND_ADDR: 0.0.0.0:8025
      MP_SMTP_TLS_CERT: /certs/server.crt
      MP_SMTP_TLS_KEY: /certs/server.key
      MP_SMTP_REQUIRE_STARTTLS: "true"
      MP_SMTP_AUTH_ACCEPT_ANY: "true"
      MP_MAX_MESSAGES: "500"
    volumes:
      - ./.dev/certs:/certs:ro
    ports:
      - "127.0.0.1:8025:8025"
    networks: [web]
    logging:
      driver: json-file
      options: {max-size: "10m", max-file: "3"}

  caddy-local:
    image: caddy:2
    container_name: amethys-caddy-local
    restart: unless-stopped
    depends_on: [account-server-local]
    ports:
      - "192.168.1.138:80:80"
      - "192.168.1.138:443:443"
    volumes:
      - ./infra/caddy/Caddyfile.local:/etc/caddy/Caddyfile:ro
      - ./website:/srv:ro
      - ./.dev/certs:/certs:ro
    networks: [web]
    cap_drop: [ALL]
    cap_add: [NET_BIND_SERVICE]
    security_opt: [no-new-privileges:true]
    logging:
      driver: json-file
      options: {max-size: "10m", max-file: "3"}

networks:
  database:
    external: true
    name: amethys_database
  web:
    driver: bridge
COMPOSE

echo "== Validation Compose =="
sudo docker compose -f compose.local.yaml config --quiet

echo "== Build application base image (without loading production Compose secrets) =="
sudo docker build --file Dockerfile.account-server --tag amethys-account-server:local .

echo "== Build local account server with development CA =="
sudo docker compose -f compose.local.yaml build account-server-local

echo "== Allow LAN access to local HTTP/HTTPS =="
sudo ufw allow from 192.168.1.0/24 to 192.168.1.138 port 80 proto tcp
sudo ufw allow from 192.168.1.0/24 to 192.168.1.138 port 443 proto tcp

echo "== Start local development services only =="
sudo docker compose -f compose.local.yaml up -d --force-recreate

echo "== Container status =="
sudo docker compose -f compose.local.yaml ps

echo "== Account service health =="
sudo docker exec amethys-account-server-local \
  curl --fail --silent http://127.0.0.1:8081/health/ready

echo
echo "Installation locale terminée."
echo "Site: https://accounts.amethys.test"
echo "Mailpit sur le serveur: http://127.0.0.1:8025"
echo "CA Windows: $ROOT/.dev/certs/ca.crt"
echo "Le script n'ouvre pas le port 25 et ne démarre pas mailserver, Cloudflare ou Certbot."
