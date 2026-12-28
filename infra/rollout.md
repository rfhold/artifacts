# Artifacts production upgrade

Use the Pantheon `artifacts` namespace and the `prod` stack. A push to
`main` deploys all three images. Keep that pipeline on hold until the
database repair and queue prerequisites below have passed. Obtain approval
for the maintenance window and live changes first.

## Repair archiving independently

1. Confirm the `artifacts-postgres` Cluster, PVC and mounted filesystem
   show 60 GiB. Keep the larger claim on rollback. Record the current
   ImageCatalog digest and the archive destination, server name and timeline.
   Verify the destination belongs to this cluster. Stop on any conflict.
2. Run `bash infra/check-restore.sh` locally with Docker Compose and Python 3.
   It builds the `cnpg` target and tests backup, WAL replay and promotion
   against temporary Garage storage. Separately quiesce production writes,
   take an independent recovery copy of `app`, roles, object data and
   `artifacts-keys`, and verify it in isolation before restarting PostgreSQL.
3. Roll out only the tested `cnpg` digest in `artifacts-postgres-images`.
   The single instance will interrupt service. Check readiness and the
   `ContinuousArchiving` condition. If startup fails, restore the recorded
   image digest and keep writes paused. The old image lacks Barman.
4. On the primary, compare successive samples of `df -h /var/lib/postgresql/data`
   and these queries in `app`:

   ```sql
   SELECT archived_count, last_archived_wal, last_archived_time,
          failed_count, last_failed_time FROM pg_stat_archiver;
   SELECT count(*) FROM pg_ls_dir('pg_wal/archive_status') f WHERE f LIKE '%.ready';
   SELECT pg_size_pretty(sum(size)) FROM pg_ls_waldir();
   ```

   Require new archive successes, a falling backlog and eventual space
   recovery. Investigate fresh failures before proceeding. Never delete WAL,
   mark segments archived manually or disable archive checks.
5. Verify a completed base backup and the next scheduled backup. Restore
   into a separate cluster with a distinct write destination, targeting a
   known transaction after the base backup. Check replay time and expected
   records, including absence of later writes. Keep the production archive
   read-only to the restore fixture. Plan a Barman plugin transition before
   upgrading to an operator that removes native object-store backups.

## Prepare JetStream

In the homelab Pantheon stacks, provision `rfhold/artifacts` under
`nats:accounts` with `environments: {prod: {credentialGeneration: 1}}`.
Allow at least 32 MiB of file storage, two streams and two consumers. Add
`{repository: rfhold/artifacts, environments: [prod]}` to
`tekton:natsRepositories` after provisioning. Check that the release task
supplies `PULUMI_NATS_CREDENTIALS` without logging its value. Both pods
read the mounted credentials at `/etc/nats/nats.creds`. Verify access to
`nats.nats.svc.cluster.local:4222` and isolation from other accounts.

Set `NATS_URL` on both processes. `ARTIFACTS_QUEUE_PREFIX` defaults to
`artifacts`. Use lowercase letters and digits in dot-separated components,
up to 64 characters total. The default subjects `artifacts.builds.v1` and
`artifacts.notifications.v1` carry UUIDs. Each stream uses the uppercase
subject with dots replaced by underscores, a `_WORKER` durable consumer,
16 MiB of file storage and a one-hour maximum age. PostgreSQL retains
unfinished jobs and republishes unclaimed IDs after 90 seconds. Attempt
leases last 60 seconds. The builder renews its lease every two seconds.

## Drain and switch

Close ingress, pause event producers and allow old consumers to finish.
Check the following counts twice, including after stopping the old processes.
Hidden messages still count. Investigate any remaining IDs before proceeding.

```sql
SELECT (SELECT count(*) FROM pgmq.q_builds) AS build_messages,
       (SELECT count(*) FROM builds WHERE status IN ('queued','running')) AS builds,
       (SELECT count(*) FROM pgmq.q_notifications) AS push_messages,
       (SELECT count(*) FROM notification_deliveries WHERE status='queued') AS deliveries;
```

Keep ingress closed through migrations. Set `artifacts:builderOnly: "true"`
in the release stack to run the builder with zero web replicas. Check
its consumer, then remove the setting and apply the same image digests
to start web and verify notification consumption. Test a
build through activation and a notification on an opted-in test device.
Check cancellation and retry behavior before reopening traffic.

For rollback, freeze submissions, drain if possible and stop both new
consumers. Reconcile unfinished IDs against PostgreSQL and any outstanding
broker deliveries before replay. Never replay completed jobs. A send that
lost its acknowledgement can reach a device twice. Keep the extension,
queue tables and migration history. Rehearse rollback on a copy before
deploying; use an application build that recognizes the applied SQLx
migrations. Removing PGMQ requires separate approval and a fresh-install
path for historical migrations 0002 and 0007.

After both processes stop and all leases expire, the following transaction
requeues unfinished IDs for the old workers. First check that every pending
build has an actor and that any matching legacy messages agree with it.
Do not roll back suspension or access enforcement with the queue transport.
Drain legacy producers again before switching forward.

```sql
BEGIN;
SELECT pgmq.send('builds',jsonb_build_object('build_id',id,'actor',actor),
                 greatest(0,ceil(extract(epoch FROM available_at-now()))::int))
FROM builds b WHERE status IN ('queued','running') AND actor IS NOT NULL
AND NOT EXISTS (SELECT FROM pgmq.q_builds q WHERE q.message->>'build_id'=b.id::text);
SELECT pgmq.send('notifications',jsonb_build_object('id',id),
                 greatest(0,ceil(extract(epoch FROM available_at-now()))::int))
FROM notification_deliveries d WHERE status='queued'
AND NOT EXISTS (SELECT FROM pgmq.q_notifications q WHERE q.message->>'id'=d.id::text);
COMMIT;
```
