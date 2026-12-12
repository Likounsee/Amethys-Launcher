#!/bin/sh
set -eu

: "${ACCOUNT_MIGRATOR_PASSWORD:?ACCOUNT_MIGRATOR_PASSWORD is required}"
: "${ACCOUNT_RUNTIME_PASSWORD:?ACCOUNT_RUNTIME_PASSWORD is required}"
: "${ACCOUNT_BACKUP_PASSWORD:?ACCOUNT_BACKUP_PASSWORD is required}"

# Read passwords from the environment inside psql instead of exposing them
# as command-line arguments in the process list.
psql --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" --set ON_ERROR_STOP=1 <<'SQL'
\getenv migrator_password ACCOUNT_MIGRATOR_PASSWORD
\getenv runtime_password ACCOUNT_RUNTIME_PASSWORD
\getenv backup_password ACCOUNT_BACKUP_PASSWORD

CREATE ROLE account_migrator LOGIN PASSWORD :'migrator_password';
CREATE ROLE account_runtime LOGIN PASSWORD :'runtime_password';
CREATE ROLE account_backup LOGIN PASSWORD :'backup_password';

GRANT CONNECT ON DATABASE amethys TO account_migrator, account_runtime, account_backup;
GRANT CREATE ON SCHEMA public TO account_migrator;
GRANT USAGE ON SCHEMA public TO account_runtime;
GRANT pg_read_all_data TO account_backup;
SQL
