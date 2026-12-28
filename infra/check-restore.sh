#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
project="artifacts-restore-$(python3 -c 'import uuid; print(uuid.uuid4().hex)')"
compose() { docker compose -p "$project" "$@"; }
cleanup() {
  compose down -v --remove-orphans
  docker image rm "$project:cnpg" >/dev/null || true
}
trap cleanup EXIT
docker build --target cnpg -t "$project:cnpg" .
compose up --wait garage
compose run --rm --build garage-init
fixture_env() {
compose config --format json | python3 -c '
import json,sys
env=json.load(sys.stdin)["services"]["garage-init"]["environment"]
for name in ("AWS_ACCESS_KEY_ID","AWS_SECRET_ACCESS_KEY"):
    print(name+"="+env[name])
'
}
docker run --rm -i --network "${project}_default" --user 26:102 \
  -e AWS_DEFAULT_REGION=garage --env-file <(fixture_env) \
  -e AWS_REQUEST_CHECKSUM_CALCULATION=when_required \
  --entrypoint sh "$project:cnpg" -es <<'CHECK'
export PGHOST=/tmp
store="--endpoint-url http://garage:3900 s3://artifacts/database fixture"
initdb -D /tmp/source -A trust >/dev/null
cat >> /tmp/source/postgresql.conf <<EOF
listen_addresses = ''
unix_socket_directories = '/tmp'
archive_mode = on
archive_command = 'barman-cloud-wal-archive -z $store %p'
EOF
barman-cloud-check-wal-archive $store
pg_ctl -D /tmp/source -w start
psql -X -v ON_ERROR_STOP=1 -c 'CREATE EXTENSION pgmq; CREATE TABLE proof(id int); INSERT INTO proof VALUES (1)'
barman-cloud-backup --immediate-checkpoint -z $store
psql -X -v ON_ERROR_STOP=1 -c 'INSERT INTO proof VALUES (2)'
psql -X -v ON_ERROR_STOP=1 -c "SELECT pg_create_restore_point('verified')"
psql -X -v ON_ERROR_STOP=1 -c 'INSERT INTO proof VALUES (3)'
pg_ctl -D /tmp/source -w stop
barman-cloud-restore $store latest /tmp/restored
cat >> /tmp/restored/postgresql.conf <<EOF
archive_mode = off
restore_command = 'barman-cloud-wal-restore $store %f %p'
recovery_target_name = 'verified'
recovery_target_action = 'promote'
EOF
touch /tmp/restored/recovery.signal
pg_ctl -D /tmp/restored -w start
for attempt in $(seq 1 60); do
  if [ "$(psql -XAtc 'SELECT pg_is_in_recovery()')" = f ]; then break; fi
  sleep 1
done
test "$(psql -XAtc 'SELECT pg_is_in_recovery()')" = f
test "$(psql -XAtc 'SELECT array_agg(id ORDER BY id) FROM proof')" = '{1,2}'
pg_ctl -D /tmp/restored -w stop
echo "Base backup and point-in-time restore passed"
CHECK
