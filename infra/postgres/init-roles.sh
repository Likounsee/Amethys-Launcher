#!/bin/sh
set -eu

: "${ACCOUNT_MIGRATOR_PASSWORD:?ACCOUNT_MIGRATOR_PASSWORD is required}"
: "${ACCOUNT_RUNTIME_PASSWORD:?ACCOUNT_RUNTIME_PASSWORD is required}"

psql --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" \
    --set ON_ERROR_STOP=1 \
    --set migrator_password="$ACCOUNT_MIGRATOR_PASSWORD" \
    --set runtime_password="$ACCOUNT_RUNTIME_PASSWORD" <<'SQL'
CREATE ROLE account_migrator LOGIN PASSWORD :'migrator_password';
CREATE ROLE account_runtime LOGIN PASSWORD :'runtime_password';

GRANT CONNECT ON DATABASE amethys TO account_migrator, account_runtime;
GRANT CREATE ON SCHEMA public TO account_migrator;
GRANT USAGE ON SCHEMA public TO account_runtime;
SQL
