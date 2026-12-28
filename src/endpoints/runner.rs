use super::Host;
use crate::runtime_sidecar::{
    ADDRESS, DEADLINE, MAX_CALLS, MAX_FRAME, MAX_JOBS, MAX_PAYLOAD, MAX_REQUEST, frame,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Cursor, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tonic::Status;
use uuid::Uuid;

const MAX_SOURCE: usize = 512 * 1024;
const HOST_DEADLINE: Duration = Duration::from_secs(3);

type Tenant = Option<(String, Uuid)>;
static ACTIVE: Mutex<Vec<Tenant>> = Mutex::new(Vec::new());

struct Permit(Tenant);

impl Permit {
    fn available(jobs: &[Tenant], tenant: &Tenant) -> bool {
        jobs.len() < MAX_JOBS
            && match tenant {
                Some((actor, id)) => {
                    jobs.iter().flatten().filter(|(a, _)| a == actor).count() < 2
                        && jobs.iter().flatten().filter(|(_, i)| i == id).count() < 4
                }
                None => jobs.iter().filter(|job| job.is_none()).count() < 2,
            }
    }

    fn acquire(tenant: Tenant) -> Result<Self, Status> {
        let mut jobs = ACTIVE.lock().unwrap();
        if !Self::available(&jobs, &tenant) {
            return Err(Status::resource_exhausted("Endpoint runtime busy"));
        }
        jobs.push(tenant.clone());
        Ok(Self(tenant))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut jobs = ACTIVE.lock().unwrap();
        let index = jobs.iter().position(|job| job == &self.0).unwrap();
        jobs.swap_remove(index);
    }
}

fn failed() -> Status {
    Status::internal("Endpoint execution failed")
}

fn expired() -> Status {
    Status::deadline_exceeded("Endpoint execution timed out")
}

fn too_large() -> Status {
    Status::resource_exhausted("Endpoint payload exceeds limit")
}

#[derive(Serialize)]
#[serde(untagged)]
enum Request<'a> {
    Validate { source: &'a str, validate: bool },
    Invoke { source: &'a str, input: Value },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Frame {
    Call { call: String, args: Vec<Value> },
    Result { result: Value },
    Error { error: String },
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Reply {
    Result(Value),
    Error(&'static str),
}

fn encode(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, Status> {
    let mut bytes = vec![0; limit + 1];
    let mut writer = Cursor::new(&mut bytes[..limit]);
    serde_json::to_writer(&mut writer, value).map_err(|_| too_large())?;
    let len = writer.position() as usize;
    bytes[len] = b'\n';
    bytes.truncate(len + 1);
    Ok(bytes)
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    host: Option<&Host<'_>>,
    request: &[u8],
) -> Result<Value, Status> {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader);
    writer.write_all(request).await.map_err(|_| failed())?;
    for calls in 0..=MAX_CALLS {
        let line = frame(&mut reader, MAX_FRAME).await.map_err(|_| failed())?;
        match serde_json::from_slice::<Frame>(&line).map_err(|_| failed())? {
            Frame::Call { call, args } => {
                let host = host.ok_or_else(failed)?;
                if calls == MAX_CALLS || line.len() > MAX_PAYLOAD + 1 {
                    return Err(too_large());
                }
                let result = tokio::select! {
                    biased;
                    _ = reader.fill_buf() => return Err(failed()),
                    result = timeout(HOST_DEADLINE, host.call(&call, Value::Array(args))) => {
                        result.map_err(|_| expired())?
                    }
                };
                let reply = match result {
                    Ok(value) => Reply::Result(value),
                    Err(_) => Reply::Error("Host call failed"),
                };
                writer
                    .write_all(&encode(&reply, MAX_PAYLOAD)?)
                    .await
                    .map_err(|_| failed())?;
            }
            terminal => {
                if !reader.fill_buf().await.map_err(|_| failed())?.is_empty() {
                    return Err(failed());
                }
                return match terminal {
                    Frame::Result { result } => Ok(result),
                    Frame::Error { error } if error == "deadline exceeded" => Err(expired()),
                    _ => Err(failed()),
                };
            }
        }
    }
    Err(failed())
}

async fn transport(host: Option<&Host<'_>>, bytes: &[u8]) -> Result<Value, Status> {
    let unavailable = || Status::unavailable("Endpoint runtime unavailable");
    match std::env::var_os("ARTIFACTS_SIDECAR").as_deref() {
        Some(mode) if mode == "1" => {
            let stream = TcpStream::connect(ADDRESS)
                .await
                .map_err(|_| unavailable())?;
            stream.set_nodelay(true).map_err(|_| unavailable())?;
            exchange(stream, host, bytes).await
        }
        #[cfg(test)]
        None => {
            let path = std::env::current_exe()
                .map_err(|_| failed())?
                .with_file_name("artifacts-runtime");
            let stream = crate::runtime_sidecar::direct(tokio::process::Command::new(path));
            exchange(stream, host, bytes).await
        }
        _ => Err(unavailable()),
    }
}

async fn execute(host: Option<&Host<'_>>, request: Request<'_>) -> Result<Value, Status> {
    let _permit = Permit::acquire(host.map(|h| (h.actor.clone(), h.id)))?;
    if let Request::Invoke { input, .. } = &request {
        encode(input, MAX_PAYLOAD)?;
    }
    let bytes = encode(&request, MAX_REQUEST)?;
    timeout(DEADLINE, transport(host, &bytes))
        .await
        .map_err(|_| expired())?
}

pub async fn validate(source: &str) -> anyhow::Result<()> {
    anyhow::ensure!(source.len() <= MAX_SOURCE, "Endpoint source exceeds limit");
    let result = execute(
        None,
        Request::Validate {
            source,
            validate: true,
        },
    )
    .await?;
    anyhow::ensure!(result == true, "Endpoint validation failed");
    Ok(())
}

pub async fn run(host: &Host<'_>, source: &str, input: Value) -> Result<Value, Status> {
    if source.len() > MAX_SOURCE {
        return Err(too_large());
    }
    execute(Some(host), Request::Invoke { source, input }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_sidecar::direct;
    use std::io;
    use tokio::process::Command;

    #[test]
    fn concurrent_limits_apply_across_users_and_artifacts() {
        let job = |user: &str, id| Some((user.to_string(), Uuid::from_u128(id)));
        let jobs = [
            job("a", 1),
            job("a", 2),
            job("b", 1),
            job("c", 1),
            job("d", 1),
            None,
            None,
        ];
        assert!(!Permit::available(&jobs, &job("a", 3)));
        assert!(!Permit::available(&jobs, &job("e", 1)));
        assert!(!Permit::available(&jobs, &None));
        assert!(Permit::available(&jobs, &job("e", 3)));
        let mut full = jobs.to_vec();
        full.push(job("e", 3));
        assert!(!Permit::available(&full, &job("f", 4)));
    }

    #[tokio::test]
    async fn enforces_source_and_encoded_byte_limits() {
        assert!(validate(&"x".repeat(MAX_SOURCE + 1)).await.is_err());
        let request = Request::Validate {
            source: "export default 1",
            validate: true,
        };
        assert_eq!(
            encode(&request, MAX_REQUEST).unwrap(),
            b"{\"source\":\"export default 1\",\"validate\":true}\n"
        );
        assert_eq!(encode(&"x", 3).unwrap(), b"\"x\"\n");
        assert!(encode(&"\n", 3).is_err());
        assert!(
            encode(
                &Reply::Result(Value::String("x".repeat(MAX_PAYLOAD))),
                MAX_PAYLOAD
            )
            .is_err()
        );
    }

    async fn fixture(script: &str) -> Result<Value, Status> {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        exchange(direct(cmd), None, b"{}\n").await
    }

    #[tokio::test]
    async fn child_has_no_inherited_environment_or_descriptors() {
        let mut cmd = Command::new("/bin/sh");
        cmd.env("SENTINEL", "private").args([
            "-c",
            r#"read x; test -z "$SENTINEL" && test ! -e /proc/self/fd/80 && echo '{"result":true}'"#,
        ]);
        // Simulate an inheritable descriptor without exposing it in the parent.
        unsafe {
            cmd.pre_exec(|| {
                if libc::dup2(2, 80) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        assert_eq!(exchange(direct(cmd), None, b"{}\n").await.unwrap(), true);
    }

    #[tokio::test]
    async fn validation_rejects_calls_and_malformed_or_unsuccessful_exits() {
        assert_eq!(
            fixture(r#"read x; echo '{"result":true}'"#).await.unwrap(),
            true
        );
        for script in [
            r#"read x; echo '{"call":"store.get","args":["a","b"]}'; read reply"#,
            r#"read x; echo '{"result":true,"error":"private"}'"#,
            r#"read x; echo '{"error":"private"}'"#,
            r#"read x; printf '{"result":true}'"#,
            r#"read x; echo '{"result":true}'; echo junk"#,
            r#"read x; echo '{"result":true}'; exit 1"#,
        ] {
            let error = fixture(script).await.unwrap_err();
            assert_eq!(error.message(), failed().message());
        }
    }

    #[tokio::test]
    async fn cancellation_interrupts_blocked_pipe() {
        let stalled = fixture("read x; read blocked");
        assert!(timeout(Duration::from_millis(100), stalled).await.is_err());
        assert_eq!(
            fixture(r#"read x; echo '{"result":42}'"#).await.unwrap(),
            42
        );
    }
}
