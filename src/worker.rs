use crate::{
    LIMIT, OWNER, builds, graph,
    queue::{self, Kind, Queue},
};
use anyhow::{Context, Result, ensure};
use object_store::ObjectStore;
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    os::unix::fs::{PermissionsExt, chown},
    path::Path,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{fs, io::AsyncReadExt, process::Command, time};
use uuid::Uuid;

#[cfg(test)]
mod tests;

struct Job {
    db: PgPool,
    blobs: Arc<dyn ObjectStore>,
    id: Uuid,
    actor: String,
    artifact: Uuid,
    version: i32,
    digest: String,
    attempt: i32,
}

pub async fn run(db: PgPool, blobs: Arc<dyn ObjectStore>) -> Result<()> {
    let mut queue = Queue::open(Kind::Builds).await?;
    loop {
        match next(&db, &blobs, &mut queue).await {
            Ok(true) => continue,
            Ok(false) => (),
            Err(e) => eprintln!("builder: {e:#}"),
        }
        time::sleep(Duration::from_millis(500)).await;
    }
}

async fn claim(db: &PgPool, blobs: &Arc<dyn ObjectStore>, id: Uuid) -> Result<Option<Job>> {
    let row = sqlx::query_as::<_, (Uuid, i32, String, i32, String)>(
        "UPDATE builds SET status='running',attempt=attempt+1,started_at=now(),error='',
        available_at=now()+interval '60 seconds',dispatch_at=now()+interval '60 seconds'
        WHERE id=$1 AND status IN ('queued','running') AND available_at<=now() AND actor IS NOT NULL
        RETURNING artifact_id,version,digest,attempt,actor",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(artifact, version, digest, attempt, actor)| Job {
        db: db.clone(),
        blobs: blobs.clone(),
        id,
        actor,
        artifact,
        version,
        digest,
        attempt,
    }))
}

async fn next(db: &PgPool, blobs: &Arc<dyn ObjectStore>, queue: &mut Queue) -> Result<bool> {
    let Some((message, id)) = queue.pull(db).await? else {
        return Ok(false);
    };
    let Some(job) = claim(db, blobs, id).await? else {
        queue::ack(message).await?;
        return Ok(true);
    };
    let result = tokio::select! {
        r=time::timeout(Duration::from_secs(120),job.build())=>r.unwrap_or_else(|_|Err(anyhow::anyhow!("Build timed out"))),
        r=job.heartbeat()=>{
            r?;
            queue::ack(message).await?;
            return Ok(true);
        },
    };
    job.finish(result).await?;
    queue::ack(message).await?;
    Ok(true)
}

impl Job {
    async fn heartbeat(&self) -> Result<()> {
        loop {
            time::sleep(Duration::from_secs(2)).await;
            let updated=sqlx::query("UPDATE builds SET available_at=now()+interval '60 seconds',dispatch_at=now()+interval '60 seconds'
                WHERE id=$1 AND attempt=$2 AND status='running' AND available_at>clock_timestamp()")
                .bind(self.id).bind(self.attempt).execute(&self.db).await?;
            if updated.rows_affected() == 0 {
                return Ok(());
            }
        }
    }

    async fn resolve(&self, tx: &mut Transaction<'_, Postgres>) -> Result<graph::Graph> {
        let graph = graph::resolve(tx, self.artifact, self.version, &self.actor).await?;
        ensure!(
            self.digest == graph.digest,
            "Shell or builder changed; request a fresh build"
        );
        Ok(graph)
    }

    async fn finish(&self, mut result: Result<Option<String>>) -> Result<()> {
        let mut tx = self.db.begin().await?;
        if matches!(result, Ok(Some(_))) {
            let running = sqlx::query(
                "SELECT id FROM builds WHERE id=$1 AND attempt=$2 AND status='running' AND available_at>clock_timestamp() FOR UPDATE",
            )
            .bind(self.id)
            .bind(self.attempt)
            .fetch_optional(&mut *tx)
            .await?;
            if running.is_none() {
                return Ok(());
            }
            // Authorization can change while the compiler runs.
            sqlx::query("SELECT id FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2 FOR UPDATE")
                .bind(OWNER).bind(self.artifact).execute(&mut *tx).await?;
            match self.resolve(&mut tx).await {
                Err(e) => result = Err(e),
                Ok(graph)
                    if graph
                        .modules
                        .values()
                        .any(|m| m.files.contains_key("artifact.json")) =>
                {
                    sqlx::query("UPDATE builds SET endpoint_abi=1 WHERE id=$1")
                        .bind(self.id)
                        .execute(&mut *tx)
                        .await?;
                }
                Ok(_) => {}
            }
        }
        let (status, output, error) = match result {
            Ok(Some(prefix)) => ("succeeded", Some(prefix), String::new()),
            Ok(None) => ("failed", None, "Compilation failed. See build logs.".into()),
            Err(e) => {
                eprintln!("build {}: {e:#}", self.id);
                let retry = self.attempt < 3
                    && (e.is::<object_store::Error>()
                        || e.is::<sqlx::Error>()
                        || e.is::<std::io::Error>());
                (if retry { "queued" } else { "failed" }, None, e.to_string())
            }
        };
        let changed=sqlx::query("UPDATE builds SET status=$3,output=$4,error=$5,finished_at=CASE WHEN $3='queued' THEN NULL ELSE now() END,
            available_at=now()+interval '5 seconds',dispatch_at=now()+interval '5 seconds'
            WHERE id=$1 AND attempt=$2 AND status='running' AND available_at>clock_timestamp()")
            .bind(self.id).bind(self.attempt).bind(status).bind(output).bind(&error).execute(&mut *tx).await?;
        if changed.rows_affected() == 0 {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO build_logs(build_id,attempt,stream,content) VALUES ($1,$2,'system',$3)",
        )
        .bind(self.id)
        .bind(self.attempt)
        .bind(format!("{status} {error}\n"))
        .execute(&mut *tx)
        .await?;
        if status == "succeeded" {
            builds::activate(&mut tx, self.id, &self.actor).await?;
        } else if status == "failed" {
            sqlx::query("UPDATE promotions SET pending=NULL WHERE pending=$1")
                .bind(self.id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn log(&self, stream: &str, content: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO build_logs(build_id,attempt,stream,content)
            SELECT id,attempt,$3,$4 FROM builds WHERE id=$1 AND attempt=$2 AND status='running' AND available_at>clock_timestamp()",
        )
        .bind(self.id)
        .bind(self.attempt)
        .bind(stream)
        .bind(content.replace('\0', "�"))
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn build(&self) -> Result<Option<String>> {
        ensure!(self.attempt <= 3, "Worker retry limit exceeded");
        let mut tx = self.db.begin().await?;
        let graph = self.resolve(&mut tx).await?;
        tx.commit().await?;
        self.log(
            "system",
            &format!(
                "Building {} ({} modules)\n",
                graph.shell_id,
                graph.modules.len()
            ),
        )
        .await?;
        if graph.shell_id == "mcp-v1" {
            let module = graph.modules.values().next().context("Missing manifest")?;
            crate::endpoints::validate(&self.blobs, &module.files).await?;
            let prefix = format!("builds/{}/{}/{}", self.digest, self.id, self.attempt);
            self.blobs
                .put(
                    &format!("{prefix}/manifest.json").into(),
                    b"[]".to_vec().into(),
                )
                .await?;
            return Ok(Some(prefix));
        }
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::set_permissions(root, std::fs::Permissions::from_mode(0o755)).await?;
        fs::write(root.join("input.json"), serde_json::to_vec(&graph)?).await?;
        let mut size = 0;
        for (key, module) in graph.modules {
            let server = module.files.contains_key("artifact.json");
            if server {
                crate::endpoints::validate(&self.blobs, &module.files).await?;
            }
            for (path, hash) in module.files {
                if server && crate::endpoints::private(&path) {
                    continue;
                }
                ensure!(
                    path.split('/').all(|s| !matches!(s, "" | ".." | "."))
                        && crate::valid_hash(&hash),
                    "Invalid source path or digest"
                );
                let dest = root.join("modules").join(&key).join(path);
                fs::create_dir_all(dest.parent().unwrap()).await?;
                let object = self.blobs.get(&format!("{OWNER}/{hash}").into()).await?;
                size += object.meta.size;
                ensure!(size <= LIMIT as u64, "Source exceeds 64 MiB");
                fs::write(dest, object.bytes().await?).await?;
            }
        }
        let dist = root.join("dist");
        fs::create_dir(&dist).await?;
        chown(&dist, Some(65534), Some(65534))?;
        if !self.compile(root).await? {
            return Ok(None);
        }
        let prefix = format!("builds/{}/{}/{}", self.digest, self.id, self.attempt);
        let mut files = vec![];
        let mut dirs = vec![dist.clone()];
        size = 0;
        while let Some(dir) = dirs.pop() {
            let mut entries = fs::read_dir(dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                let ty = entry.file_type().await?;
                if ty.is_dir() {
                    dirs.push(entry.path());
                    continue;
                }
                ensure!(ty.is_file(), "Unexpected output type");
                size += entry.metadata().await?.len();
                ensure!(
                    size <= LIMIT as u64 && files.len() < 2048,
                    "Build output too large"
                );
                let path = entry.path();
                let name = path.strip_prefix(&dist)?.to_string_lossy().to_string();
                self.blobs
                    .put(
                        &format!("{prefix}/{name}").into(),
                        fs::read(path).await?.into(),
                    )
                    .await?;
                files.push(name);
            }
        }
        ensure!(
            files.iter().any(|p| p == "index.html"),
            "No index.html produced"
        );
        self.blobs
            .put(
                &format!("{prefix}/manifest.json").into(),
                serde_json::to_vec(&files)?.into(),
            )
            .await?;
        Ok(Some(prefix))
    }

    async fn compile(&self, root: &Path) -> Result<bool> {
        let mut cmd = Command::new("/usr/local/bin/node");
        cmd.arg("--max-old-space-size=512")
            .arg("/opt/builder/compile.mjs")
            .arg(root)
            .arg("/opt/shells")
            .env_clear()
            .env("NODE_ENV", "production")
            .env("RAYON_NUM_THREADS", "2")
            .current_dir(root)
            .uid(65534)
            .gid(65534)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        restrict(&mut cmd)?;
        let mut child = cmd.spawn()?;
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let (mut out, mut err) = ([0; 8192], [0; 8192]);
        let (mut a, mut b, mut size) = (true, true, 0);
        while a || b {
            let (stream, bytes) = tokio::select! {
                n=stdout.read(&mut out),if a=>{let n=n?;a=n>0;("stdout",&out[..n])},
                n=stderr.read(&mut err),if b=>{let n=n?;b=n>0;("stderr",&err[..n])},
            };
            size += bytes.len();
            ensure!(size <= 2 * 1024 * 1024, "Compiler log limit exceeded");
            if !bytes.is_empty() {
                self.log(stream, &String::from_utf8_lossy(bytes)).await?
            }
        }
        Ok(child.wait().await?.success())
    }
}

fn restrict(cmd: &mut Command) -> Result<()> {
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
    let filter: BpfProgram = SeccompFilter::new(
        [
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_io_uring_setup,
            libc::SYS_ptrace,
        ]
        .into_iter()
        .map(|n| (n, vec![]))
        .collect(),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    // Install only in the compiler process, before exec; the worker needs PG and S3.
    unsafe {
        cmd.pre_exec(move || {
            let limit = libc::rlimit {
                rlim_cur: 60,
                rlim_max: 60,
            };
            if libc::setrlimit(libc::RLIMIT_CPU, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            seccompiler::apply_filter(&filter)
                .map_err(|_| std::io::ErrorKind::PermissionDenied.into())
        });
    }
    Ok(())
}
