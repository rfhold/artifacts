use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    },
    net::TcpSocket,
    process::{Child, Command},
    sync::Semaphore,
    time::{Instant, timeout_at},
};

pub const ADDRESS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9911);
pub const MAX_JOBS: usize = 8;
pub const MAX_REQUEST: usize = 1024 * 1024;
pub const MAX_PAYLOAD: usize = 256 * 1024;
pub const MAX_FRAME: usize = MAX_PAYLOAD + b"{\"result\":}".len();
pub const MAX_CALLS: usize = 32;
pub const DEADLINE: Duration = Duration::from_secs(5);

fn restrict(cmd: &mut Command) -> anyhow::Result<()> {
    let filter: BpfProgram = SeccompFilter::new(
        [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_io_uring_setup,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_pidfd_getfd,
        ]
        .into_iter()
        .map(|n| (n, vec![]))
        .collect(),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    // Only syscalls after fork. Keep Rust's exec error pipe usable until exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            for (resource, limit) in [
                (libc::RLIMIT_CPU, DEADLINE.as_secs()),
                (libc::RLIMIT_AS, 512 * 1024 * 1024),
                (libc::RLIMIT_CORE, 0),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: limit,
                    rlim_max: limit,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            seccompiler::apply_filter(&filter).map_err(|_| io::ErrorKind::PermissionDenied.into())
        });
    }
    Ok(())
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub async fn frame(reader: &mut (impl AsyncBufRead + Unpin), limit: usize) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut line)
        .await?;
    if !line.starts_with(b"{") || !line.ends_with(b"}\n") {
        return Err(invalid());
    }
    Ok(line)
}

async fn relay(
    child: &mut Child,
    mut client: impl AsyncBufRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    mut request: Vec<u8>,
) -> io::Result<()> {
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    for calls in 0..=MAX_CALLS {
        // The protocol alternates strictly. EOF or pipelined data cancels the job.
        let output = tokio::select! {
            biased;
            _ = client.fill_buf() => return Err(invalid()),
            data = async {
                stdin.write_all(&request).await?;
                frame(&mut stdout, MAX_FRAME).await
            } => data?,
        };
        if output.starts_with(b"{\"call\":") {
            if calls == MAX_CALLS || output.len() > MAX_PAYLOAD + 1 {
                return Err(invalid());
            }
            request = tokio::select! {
                biased;
                _ = stdout.fill_buf() => return Err(invalid()),
                data = async {
                    writer.write_all(&output).await?;
                    frame(&mut client, MAX_PAYLOAD).await
                } => data?,
            };
        } else {
            if !output.starts_with(b"{\"result\":") && !output.starts_with(b"{\"error\":") {
                return Err(invalid());
            }
            drop(stdin);
            // Never forward a terminal frame before confirming a clean exit.
            return tokio::select! {
                biased;
                _ = client.fill_buf() => Err(invalid()),
                result = async {
                    if !stdout.fill_buf().await?.is_empty() || !child.wait().await?.success() {
                        return Err(invalid());
                    }
                    writer.write_all(&output).await?;
                    writer.shutdown().await
                } => result,
            };
        }
    }
    Err(invalid())
}

async fn session(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    mut cmd: Command,
) -> anyhow::Result<()> {
    let until = Instant::now() + DEADLINE;
    let (reader, writer) = tokio::io::split(stream);
    let mut client = BufReader::new(reader);
    let request = timeout_at(until, frame(&mut client, MAX_REQUEST)).await??;
    cmd.env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    restrict(&mut cmd)?;
    let mut child = cmd.spawn()?;
    let result = timeout_at(until, relay(&mut child, client, writer, request)).await;
    if child.id().is_some() {
        let _ = child.kill().await;
    }
    result??;
    Ok(())
}

pub async fn serve() -> anyhow::Result<()> {
    let path = std::env::current_exe()?.with_file_name("artifacts-runtime");
    anyhow::ensure!(path.is_file(), "Missing runtime executable");
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind(ADDRESS.into())?;
    let listener = socket.listen(MAX_JOBS as u32)?;
    let capacity = Arc::new(Semaphore::new(MAX_JOBS));
    loop {
        let (stream, peer) = listener.accept().await?;
        if !peer.ip().is_loopback() || stream.set_nodelay(true).is_err() {
            continue;
        }
        let Ok(slot) = capacity.clone().try_acquire_owned() else {
            continue;
        };
        let cmd = Command::new(&path);
        tokio::spawn(async move {
            let _slot = slot;
            let _ = session(stream, cmd).await;
        });
    }
}

#[cfg(test)]
pub fn direct(cmd: Command) -> tokio::io::DuplexStream {
    let (gateway, worker) = tokio::io::duplex(8192);
    tokio::spawn(async move {
        let _ = session(worker, cmd).await;
    });
    gateway
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::{TcpListener, TcpStream},
        task::JoinHandle,
        time::timeout,
    };

    async fn connection(script: &str) -> (BufReader<TcpStream>, JoinHandle<anyhow::Result<()>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        (BufReader::new(client), tokio::spawn(session(stream, cmd)))
    }

    #[tokio::test]
    async fn loopback_preserves_call_and_reply_bytes() {
        let (mut client, job) = connection(
            r#"
            read request
            echo '{"call":"store.get","args":["tasks","a"]}'
            IFS= read -r reply
            printf '%s\n' "$reply"
        "#,
        )
        .await;
        client
            .write_all(b"{\"source\":\"fixture\",\"input\":null}\n")
            .await
            .unwrap();
        assert_eq!(
            frame(&mut client, MAX_PAYLOAD).await.unwrap(),
            b"{\"call\":\"store.get\",\"args\":[\"tasks\",\"a\"]}\n"
        );
        let reply = b"{\"result\": {\"key\": \"data\\nvalue\"}}\n";
        client.write_all(reply).await.unwrap();
        assert_eq!(frame(&mut client, MAX_FRAME).await.unwrap(), reply);
        assert!(client.fill_buf().await.unwrap().is_empty());
        job.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn loopback_withholds_result_on_failed_exit() {
        let (mut client, job) = connection(r#"read request; echo '{"result":true}'; exit 1"#).await;
        client.write_all(b"{}\n").await.unwrap();
        assert!(client.fill_buf().await.unwrap().is_empty());
        assert!(job.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn disconnect_terminates_stalled_worker_before_deadline() {
        let (mut client, job) = connection(
            r#"
            read request
            echo '{"call":"store.get","args":["tasks","a"]}'
            exec /bin/sleep 10
        "#,
        )
        .await;
        client.write_all(b"{}\n").await.unwrap();
        frame(&mut client, MAX_FRAME).await.unwrap();
        drop(client);
        assert!(
            timeout(Duration::from_secs(1), job)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn frames_require_a_bounded_complete_line() {
        for data in ["{}\n", "{ }\n", "{}", "garbage\n"] {
            let mut reader = data.as_bytes();
            assert_eq!(frame(&mut reader, 2).await.is_ok(), data == "{}\n");
        }
    }
}
