#[cfg(unix)]
use crate::ipc::client::{configure_nonblocking_socket, last_errno};
use crate::ipc::protocol::{IpcError, IpcRequest, IpcResponse};
use crate::ipc::socket_path::SocketPathResolver;
#[cfg(unix)]
use std::ffi::CString;
use std::future::Future;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
#[cfg(unix)]
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(unix)]
use tokio::net::UnixListener;
#[cfg(windows)]
use tokio::net::windows::named_pipe::ServerOptions;
#[cfg(windows)]
use tokio::net::TcpListener;
use tokio::sync::watch;

pub type IpcRequestHandler =
    Arc<dyn Fn(IpcRequest) -> Pin<Box<dyn Future<Output = IpcResponse> + Send>> + Send + Sync>;

struct ServerRuntimeState {
    shutdown_tx: Option<watch::Sender<bool>>,
    accept_task: Option<tokio::task::JoinHandle<()>>,
    #[cfg(windows)]
    tcp_accept_task: Option<tokio::task::JoinHandle<()>>,
    #[cfg(windows)]
    loopback_tcp_port: Option<u16>,
    #[cfg(unix)]
    bound_dev: libc::dev_t,
    #[cfg(unix)]
    bound_ino: libc::ino_t,
    is_running: bool,
}

pub struct IpcServer {
    pub socket_path: String,
    handler: IpcRequestHandler,
    state: Mutex<ServerRuntimeState>,
}

impl IpcServer {
    const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

    pub fn new(socket_path: Option<&str>, handler: IpcRequestHandler) -> Self {
        Self {
            socket_path: SocketPathResolver::resolve(socket_path),
            handler,
            state: Mutex::new(ServerRuntimeState {
                shutdown_tx: None,
                accept_task: None,
                #[cfg(windows)]
                tcp_accept_task: None,
                #[cfg(windows)]
                loopback_tcp_port: None,
                #[cfg(unix)]
                bound_dev: 0,
                #[cfg(unix)]
                bound_ino: 0,
                is_running: false,
            }),
        }
    }

    /// Local target passed as the right-hand side of `ssh -R <remote_sock>:<local_target>`.
    /// - On Unix: the local Unix domain socket path directly.
    /// - On Windows: `127.0.0.1:<ephemeral_port>` because Windows OpenSSH does not reliably
    ///   reverse-forward remote Unix sockets onto Windows Named Pipes.
    pub fn ssh_forward_target(&self) -> String {
        #[cfg(windows)]
        {
            let guard = self.state.lock().expect("ipc server mutex poisoned");
            if let Some(port) = guard.loopback_tcp_port {
                return format!("127.0.0.1:{port}");
            }
        }
        self.socket_path.clone()
    }

    #[cfg(unix)]
    pub fn start(&self) -> Result<(), IpcError> {
        let mut guard = self.state.lock().expect("ipc server mutex poisoned");
        if guard.is_running {
            return Ok(());
        }

        let addr = SocketPathResolver::make_sockaddr_un(&self.socket_path)?;
        if let Some(parent) = Path::new(&self.socket_path).parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    IpcError::BindFailed(
                        self.socket_path.clone(),
                        e.raw_os_error().unwrap_or(libc::EIO),
                    )
                })?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }

        prepare_socket_path_for_bind(&self.socket_path)?;

        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(IpcError::BindFailed(self.socket_path.clone(), last_errno()));
        }
        configure_nonblocking_socket(fd);

        let bind_rc = unsafe {
            libc::bind(
                fd,
                &addr as *const libc::sockaddr_un as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
            )
        };
        if bind_rc != 0 {
            let err = last_errno();
            unsafe { libc::close(fd) };
            return Err(IpcError::BindFailed(self.socket_path.clone(), err));
        }

        let c_path = CString::new(self.socket_path.as_str())
            .map_err(|_| IpcError::BindFailed(self.socket_path.clone(), libc::EINVAL))?;

        // Enforce owner-only 0600 permissions BEFORE listen()
        if unsafe { libc::chmod(c_path.as_ptr(), 0o600) } != 0 {
            let err = last_errno();
            unsafe {
                libc::unlink(c_path.as_ptr());
                libc::close(fd);
            }
            return Err(IpcError::BindFailed(self.socket_path.clone(), err));
        }

        if unsafe { libc::listen(fd, 128) } != 0 {
            let err = last_errno();
            unsafe {
                libc::unlink(c_path.as_ptr());
                libc::close(fd);
            }
            return Err(IpcError::ListenFailed(self.socket_path.clone(), err));
        }

        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::lstat(c_path.as_ptr(), &mut st) } == 0 {
            guard.bound_dev = st.st_dev;
            guard.bound_ino = st.st_ino;
        } else {
            guard.bound_dev = 0;
            guard.bound_ino = 0;
        }

        let std_listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
        let listener = UnixListener::from_std(std_listener).map_err(|e| {
            unsafe { libc::unlink(c_path.as_ptr()) };
            IpcError::ListenFailed(
                self.socket_path.clone(),
                e.raw_os_error().unwrap_or(libc::EIO),
            )
        })?;

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let handler = Arc::clone(&self.handler);

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let h = Arc::clone(&handler);
                                tokio::spawn(async move {
                                    handle_connection(stream, h, Self::MAX_LINE_BYTES).await;
                                });
                            }
                            Err(_) => {
                                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                            }
                        }
                    }
                }
            }
        });

        guard.shutdown_tx = Some(shutdown_tx);
        guard.accept_task = Some(task);
        guard.is_running = true;
        Ok(())
    }

    #[cfg(windows)]
    pub fn start(&self) -> Result<(), IpcError> {
        let mut guard = self.state.lock().expect("ipc server mutex poisoned");
        if guard.is_running {
            return Ok(());
        }

        let pipe_name = SocketPathResolver::windows_pipe_name(&self.socket_path);
        let first_server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_name)
            .map_err(|e| {
                let code = e.raw_os_error().unwrap_or(1);
                // ERROR_ACCESS_DENIED (5) or ERROR_PIPE_BUSY (231) when another daemon holds first_pipe_instance
                if code == 5 || code == 231 {
                    IpcError::DaemonAlreadyRunning(self.socket_path.clone())
                } else {
                    IpcError::BindFailed(self.socket_path.clone(), code)
                }
            })?;

        // Bind a local-only ephemeral TCP listener for Windows OpenSSH reverse tunnels
        // (`ssh -R ~/.tether/tether.sock:127.0.0.1:<port>`).
        let (tcp_listener, tcp_port) = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(std_tcp) => {
                let port = std_tcp.local_addr().ok().map(|a| a.port());
                let _ = std_tcp.set_nonblocking(true);
                match TcpListener::from_std(std_tcp) {
                    Ok(tl) => (Some(tl), port),
                    Err(_) => (None, None),
                }
            }
            Err(_) => (None, None),
        };

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let handler = Arc::clone(&self.handler);
        let pipe_name_loop = pipe_name.clone();

        let task = tokio::spawn(async move {
            let mut server = first_server;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    conn = server.connect() => {
                        match conn {
                            Ok(()) => {
                                let connected = server;
                                let h = Arc::clone(&handler);
                                tokio::spawn(async move {
                                    handle_connection(connected, h, Self::MAX_LINE_BYTES).await;
                                });
                                match ServerOptions::new().create(&pipe_name_loop) {
                                    Ok(next) => server = next,
                                    Err(_) => {
                                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                                        match ServerOptions::new().create(&pipe_name_loop) {
                                            Ok(next) => server = next,
                                            Err(_) => break,
                                        }
                                    }
                                }
                            }
                            Err(_) => {
                                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                            }
                        }
                    }
                }
            }
        });

        let tcp_task = tcp_listener.map(|listener| {
            let mut tcp_shutdown_rx = shutdown_tx.subscribe();
            let tcp_handler = Arc::clone(&self.handler);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        changed = tcp_shutdown_rx.changed() => {
                            if changed.is_err() || *tcp_shutdown_rx.borrow() {
                                break;
                            }
                        }
                        accepted = listener.accept() => {
                            match accepted {
                                Ok((stream, _)) => {
                                    let h = Arc::clone(&tcp_handler);
                                    tokio::spawn(async move {
                                        handle_connection(stream, h, Self::MAX_LINE_BYTES).await;
                                    });
                                }
                                Err(_) => {
                                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                                }
                            }
                        }
                    }
                }
            })
        });

        guard.shutdown_tx = Some(shutdown_tx);
        guard.accept_task = Some(task);
        guard.tcp_accept_task = tcp_task;
        guard.loopback_tcp_port = tcp_port;
        guard.is_running = true;
        Ok(())
    }

    pub fn stop(&self) {
        let mut guard = self.state.lock().expect("ipc server mutex poisoned");
        if !guard.is_running {
            return;
        }
        guard.is_running = false;
        if let Some(tx) = guard.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = guard.accept_task.take() {
            task.abort();
        }
        #[cfg(windows)]
        {
            if let Some(task) = guard.tcp_accept_task.take() {
                task.abort();
            }
            guard.loopback_tcp_port = None;
        }
        #[cfg(unix)]
        {
            // Unlink socket only if it still refers to our bound inode
            if let Ok(c_path) = CString::new(self.socket_path.as_str()) {
                let mut st: libc::stat = unsafe { std::mem::zeroed() };
                if unsafe { libc::lstat(c_path.as_ptr(), &mut st) } == 0
                    && (st.st_mode & libc::S_IFMT) == libc::S_IFSOCK
                    && (guard.bound_ino == 0
                        || (st.st_dev == guard.bound_dev && st.st_ino == guard.bound_ino))
                {
                    unsafe {
                        libc::unlink(c_path.as_ptr());
                    }
                }
            }
            guard.bound_dev = 0;
            guard.bound_ino = 0;
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn handle_connection<S>(mut stream: S, handler: IpcRequestHandler, max_line_bytes: usize)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut read_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 16_384];

    loop {
        match stream.read(&mut chunk).await {
            Ok(0) => {
                // Peer EOF: process leftover bytes if any
                if !read_buf.is_empty() {
                    let frame = std::mem::take(&mut read_buf);
                    if frame.len() > max_line_bytes {
                        let resp = IpcResponse::failure(
                            "",
                            IpcError::MessageTooLarge(frame.len()).to_string(),
                        );
                        let _ = write_response(&mut stream, &resp).await;
                    } else if !frame.iter().all(|b| b.is_ascii_whitespace()) {
                        let resp = dispatch_frame(&frame, &handler).await;
                        let _ = write_response(&mut stream, &resp).await;
                    }
                }
                break;
            }
            Ok(n) => {
                read_buf.extend_from_slice(&chunk[..n]);
                let mut line_start = 0usize;
                let mut close_conn = false;

                while let Some(rel_nl) = read_buf[line_start..].iter().position(|&b| b == b'\n') {
                    let nl_pos = line_start + rel_nl;
                    let mut line_end = nl_pos;
                    if line_end > line_start && read_buf[line_end - 1] == b'\r' {
                        line_end -= 1;
                    }
                    let line_len = line_end - line_start;
                    if line_len > max_line_bytes {
                        let resp = IpcResponse::failure(
                            "",
                            IpcError::MessageTooLarge(line_len).to_string(),
                        );
                        if write_response(&mut stream, &resp).await.is_err() {
                            close_conn = true;
                            break;
                        }
                    } else if line_len > 0 {
                        let frame = read_buf[line_start..line_end].to_vec();
                        let resp = dispatch_frame(&frame, &handler).await;
                        if write_response(&mut stream, &resp).await.is_err() {
                            close_conn = true;
                            break;
                        }
                    }
                    line_start = nl_pos + 1;
                }

                if line_start > 0 {
                    read_buf.drain(..line_start);
                }
                if close_conn {
                    break;
                }
                if read_buf.len() > max_line_bytes {
                    let resp = IpcResponse::failure(
                        "",
                        IpcError::MessageTooLarge(read_buf.len()).to_string(),
                    );
                    let _ = write_response(&mut stream, &resp).await;
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

async fn dispatch_frame(frame: &[u8], handler: &IpcRequestHandler) -> IpcResponse {
    match serde_json::from_slice::<IpcRequest>(frame) {
        Ok(req) => handler(req).await,
        Err(e) => IpcResponse::failure("", format!("Malformed JSON request: {e}")),
    }
}

async fn write_response<S>(stream: &mut S, resp: &IpcResponse) -> Result<(), std::io::Error>
where
    S: AsyncWrite + Unpin,
{
    let mut encoded = serde_json::to_vec(resp).unwrap_or_else(|_| {
        b"{\"id\":\"\",\"ok\":false,\"error\":\"Failed to encode IPC response\"}".to_vec()
    });
    encoded.push(b'\n');
    stream.write_all(&encoded).await?;
    stream.flush().await
}

#[cfg(unix)]
enum ProbeResult {
    ActiveDaemon,
    Stale,
    Error(i32),
}

#[cfg(unix)]
fn prepare_socket_path_for_bind(socket_path: &str) -> Result<(), IpcError> {
    let c_path = CString::new(socket_path)
        .map_err(|_| IpcError::BindFailed(socket_path.to_string(), libc::EINVAL))?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::lstat(c_path.as_ptr(), &mut st) } != 0 {
        let err = last_errno();
        if err == libc::ENOENT {
            return Ok(());
        }
        return Err(IpcError::SocketBusyOrInaccessible(
            socket_path.to_string(),
            err,
        ));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(IpcError::PathIsNotSocket(socket_path.to_string()));
    }

    match probe_existing_socket(socket_path, 100) {
        ProbeResult::ActiveDaemon => Err(IpcError::DaemonAlreadyRunning(socket_path.to_string())),
        ProbeResult::Stale => {
            if unsafe { libc::unlink(c_path.as_ptr()) } != 0 {
                let err = last_errno();
                if err != libc::ENOENT {
                    return Err(IpcError::SocketBusyOrInaccessible(
                        socket_path.to_string(),
                        err,
                    ));
                }
            }
            Ok(())
        }
        ProbeResult::Error(err) => Err(IpcError::SocketBusyOrInaccessible(
            socket_path.to_string(),
            err,
        )),
    }
}

#[cfg(unix)]
fn probe_existing_socket(socket_path: &str, timeout_ms: i32) -> ProbeResult {
    let Ok(addr) = SocketPathResolver::make_sockaddr_un(socket_path) else {
        return ProbeResult::Error(libc::ENAMETOOLONG);
    };
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return ProbeResult::Error(last_errno());
    }
    configure_nonblocking_socket(fd);

    let rc = unsafe {
        libc::connect(
            fd,
            &addr as *const libc::sockaddr_un as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
        )
    };
    let result = if rc == 0 {
        ProbeResult::ActiveDaemon
    } else {
        let err = last_errno();
        if err == libc::ECONNREFUSED || err == libc::ENOENT {
            ProbeResult::Stale
        } else if err == libc::EINPROGRESS {
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            let poll_rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if poll_rc > 0 {
                let mut sock_err: libc::c_int = 0;
                let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                if unsafe {
                    libc::getsockopt(
                        fd,
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        &mut sock_err as *mut _ as *mut libc::c_void,
                        &mut len,
                    )
                } == 0
                {
                    if sock_err == 0 {
                        ProbeResult::ActiveDaemon
                    } else if sock_err == libc::ECONNREFUSED || sock_err == libc::ENOENT {
                        ProbeResult::Stale
                    } else {
                        ProbeResult::Error(sock_err)
                    }
                } else {
                    ProbeResult::Error(libc::ETIMEDOUT)
                }
            } else {
                ProbeResult::Error(libc::ETIMEDOUT)
            }
        } else {
            ProbeResult::Error(err)
        }
    };
    unsafe {
        libc::close(fd);
    }
    result
}
