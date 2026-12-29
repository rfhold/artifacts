# Artifacts production operations

Pushes to `main` publish the web, builder and database images together.
After cutover, Homelab verifies `published-images` and deploys the `prod` stack to the Pantheon `artifacts` namespace.
Check deployment status separately from publication.

## PostgreSQL recovery

Check `ContinuousArchiving` and `LastBackupSucceeded` on the
`artifacts-postgres` Cluster and compare successive samples on its primary:

```sql
SELECT archived_count, last_archived_wal, last_archived_time,
       failed_count, last_failed_time FROM pg_stat_archiver;
SELECT count(*) FROM pg_ls_dir('pg_wal/archive_status') f WHERE f LIKE '%.ready';
SELECT pg_size_pretty(sum(size)) FROM pg_ls_waldir();
```

If the backlog grows, check the archiver logs, Barman tools, bucket access
and available space. Never delete WAL or mark it archived by hand.
Keep the 60 GiB claim. Migrate to the Barman plugin before upgrading to
a CloudNativePG release that removes native object-store backups.

Run `bash infra/check-restore.sh` with Docker Compose and Python 3 to test
the database image against temporary Garage storage. For production
verification, restore a completed backup into an isolated instance with
archiving disabled and read-only access to the source archive. Recover to
a named restore point after the backup. Verify promotion, replay position,
expected records and exclusion of later writes. Protect independent copies
of the database, roles, object data and `artifacts-keys` before recovery.

## JetStream

The homelab Pantheon stacks provision the `rfhold/artifacts` production
account in `nats:accounts` and its binding in `tekton:natsRepositories`.
The Homelab deployment runner supplies `PULUMI_NATS_CREDENTIALS`. Both processes connect to
`nats.nats.svc.cluster.local:4222` using `/etc/nats/nats.creds`.

The default subjects `artifacts.builds.v1` and `artifacts.notifications.v1`
carry UUIDs. Each stream uses the uppercase subject with dots replaced by
underscores, a `_WORKER` durable consumer, 16 MiB of file storage and a
one-hour maximum age. PostgreSQL retains unfinished jobs and republishes
unclaimed IDs after 90 seconds. Attempt leases last 60 seconds. The builder
renews its lease every two seconds.

During recovery, compare outstanding deliveries with unfinished jobs in
PostgreSQL. Never replay completed jobs. A notification whose acknowledgement
was lost may reach a device twice. Use a release compatible with all applied
SQLx migrations. Historical migrations still require the PGMQ extension.
