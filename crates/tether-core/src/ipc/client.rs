use crate::ipc::protocol::{IpcError, IpcRequest, IpcResponse};
use crate::ipc::socket_path::SocketPathResolver;
use std::time::{Duration, Instant};

pub struct IpcClient;

impl IpcClient {
    const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

    #[cfg(unix)]
    pub fn send_sync(
        request: &IpcRequest,
        socket_path: Option<&str>,
        timeout_ms: u64,
    ) -> Result<IpcResponse, IpcError> {
        let resolved = SocketPathResolver::resolve(socket_path);
        let addr = SocketPathResolver::make_sockaddr_un(&resolved)?;
        let effective_timeout_ms = timeout_ms.max(1);
        let deadline = Instant::now() + Duration::from_millis(effective_timeout_ms);

        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(IpcError::ConnectFailed(resolved, last_errno()));
        }
        let _guard = FdGuard(fd);
        configure_nonblocking_socket(fd);

        // 1. Non-blocking connect with monotonic deadline
        let rc = unsafe {
            libc::connect(
                fd,
                &addr as *const libc::sockaddr_un as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            let err = last_errno();
            if err == libc::EINPROGRESS {
                wait_poll(fd, libc::POLLOUT, deadline, effective_timeout_ms)?;
                let mut sock_err: libc::c_int = 0;
                let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                let gso = unsafe {
                    libc::getsockopt(
                        fd,
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        &mut sock_err as *mut _ as *mut libc::c_void,
                        &mut len,
                    )
                };
                if gso != 0 {
                    return Err(IpcError::ConnectFailed(resolved, last_errno()));
                }
                if sock_err != 0 {
                    return Err(IpcError::ConnectFailed(resolved, sock_err));
                }
            } else {
                return Err(IpcError::ConnectFailed(resolved, err));
            }
        }

        // 2. Encode and write request + '\n'
        let mut payload = serde_json::to_vec(request)
            .map_err(|e| IpcError::MalformedResponse(e.to_string()))?;
        payload.push(b'\n');

        let mut sent = 0usize;
        while sent < payload.len() {
            let n = unsafe {
                libc::write(
                    fd,
                    payload[sent..].as_ptr() as *const libc::c_void,
                    payload.len() - sent,
                )
            };
            if n > 0 {
                sent += n as usize;
            } else {
                let err = last_errno();
                if err == libc::EINTR {
                    continue;
                }
                if err == libc::EAGAIN || err == libc::EWOULDBLOCK {
                    wait_poll(fd, libc::POLLOUT, deadline, effective_timeout_ms)?;
                    continue;
                }
                return Err(IpcError::WriteFailed(err));
            }
        }

        // 3. Read response line until '\n'
        let mut response_buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(nl_idx) = response_buf.iter().position(|&b| b == b'\n') {
                let mut frame = &response_buf[..nl_idx];
                if frame.last() == Some(&b'\r') {
                    frame = &frame[..frame.len() - 1];
                }
                return serde_json::from_slice::<IpcResponse>(frame)
                    .map_err(|e| IpcError::MalformedResponse(e.to_string()));
            }
            if response_buf.len() > Self::MAX_RESPONSE_BYTES {
                return Err(IpcError::MessageTooLarge(response_buf.len()));
            }
            let n =
                unsafe { libc::read(fd, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
            if n > 0 {
                response_buf.extend_from_slice(&chunk[..n as usize]);
            } else if n == 0 {
                return Err(IpcError::UnexpectedEof);
            } else {
                let err = last_errno();
                if err == libc::EINTR {
                    continue;
                }
                if err == libc::EAGAIN || err == libc::EWOULDBLOCK {
                    wait_poll(fd, libc::POLLIN, deadline, effective_timeout_ms)?;
                    continue;
                }
                return Err(IpcError::ReadFailed(err));
            }
        }
    }

    #[cfg(windows)]
    async fn send_windows_async(
        request: &IpcRequest,
        socket_path: Option<&str>,
        timeout_ms: u64,
    ) -> Result<IpcResponse, IpcError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::windows::named_pipe::ClientOptions;

        let resolved = SocketPathResolver::resolve(socket_path);
        let pipe_name = SocketPathResolver::windows_pipe_name(&resolved);
        let effective_timeout_ms = timeout_ms.max(1);
        let deadline = Instant::now() + Duration::from_millis(effective_timeout_ms);

        // 1. Connect to Windows Named Pipe, retrying briefly on ERROR_PIPE_BUSY (231)
        let mut client = loop {
            match ClientOptions::new().open(&pipe_name) {
                Ok(c) => break c,
                Err(e) if e.raw_os_error() == Some(231) => {
                    if Instant::now() >= deadline {
                        return Err(IpcError::Timeout(effective_timeout_ms));
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(e) => {
                    return Err(IpcError::ConnectFailed(
                        resolved,
                        e.raw_os_error().unwrap_or(1),
                    ));
                }
            }
        };

        // 2. Encode and write request + '\n'
        let mut payload = serde_json::to_vec(request)
            .map_err(|e| IpcError::MalformedResponse(e.to_string()))?;
        payload.push(b'\n');

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(IpcError::Timeout(effective_timeout_ms));
        }
        match tokio::time::timeout(rem, async {
            client.write_all(&payload).await?;
            client.flush().await
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(IpcError::WriteFailed(e.raw_os_error().unwrap_or(1))),
            Err(_) => return Err(IpcError::Timeout(effective_timeout_ms)),
        }

        // 3. Read response line until '\n'
        let mut response_buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(nl_idx) = response_buf.iter().position(|&b| b == b'\n') {
                let mut frame = &response_buf[..nl_idx];
                if frame.last() == Some(&b'\r') {
                    frame = &frame[..frame.len() - 1];
                }
                return serde_json::from_slice::<IpcResponse>(frame)
                    .map_err(|e| IpcError::MalformedResponse(e.to_string()));
            }
            if response_buf.len() > Self::MAX_RESPONSE_BYTES {
                return Err(IpcError::MessageTooLarge(response_buf.len()));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(IpcError::Timeout(effective_timeout_ms));
            }
            match tokio::time::timeout(rem, client.read(&mut chunk)).await {
                Ok(Ok(0)) => return Err(IpcError::UnexpectedEof),
                Ok(Ok(n)) => response_buf.extend_from_slice(&chunk[..n]),
                Ok(Err(e)) => return Err(IpcError::ReadFailed(e.raw_os_error().unwrap_or(1))),
                Err(_) => return Err(IpcError::Timeout(effective_timeout_ms)),
            }
        }
    }

    #[cfg(windows)]
    pub fn send_sync(
        request: &IpcRequest,
        socket_path: Option<&str>,
        timeout_ms: u64,
    ) -> Result<IpcResponse, IpcError> {
        let req_clone = request.clone();
        let sock_clone = socket_path.map(str::to_string);
        if tokio::runtime::Handle::try_current().is_ok() {
            // Avoid nested block_on inside an active Tokio worker thread
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| IpcError::ConnectFailed(String::new(), e.raw_os_error().unwrap_or(1)))?;
                rt.block_on(Self::send_windows_async(
                    &req_clone,
                    sock_clone.as_deref(),
                    timeout_ms,
                ))
            })
            .join()
            .map_err(|_| IpcError::ReadFailed(1))?
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| IpcError::ConnectFailed(String::new(), e.raw_os_error().unwrap_or(1)))?;
            rt.block_on(Self::send_windows_async(
                &req_clone,
                sock_clone.as_deref(),
                timeout_ms,
            ))
        }
    }

    pub async fn send(
        request: IpcRequest,
        socket_path: Option<String>,
        timeout_ms: u64,
    ) -> Result<IpcResponse, IpcError> {
        #[cfg(windows)]
        {
            Self::send_windows_async(&request, socket_path.as_deref(), timeout_ms).await
        }
        #[cfg(unix)]
        {
            tokio::task::spawn_blocking(move || {
                Self::send_sync(&request, socket_path.as_deref(), timeout_ms)
            })
            .await
            .map_err(|e| IpcError::MalformedResponse(e.to_string()))?
        }
    }
}

#[cfg(unix)]
struct FdGuard(libc::c_int);

#[cfg(unix)]
impl Drop for FdGuard {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[cfg(unix)]
pub(crate) fn configure_nonblocking_socket(fd: libc::c_int) {
    unsafe {
        let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let flags = libc::fcntl(fd, libc::F_GETFL, 0);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        #[cfg(target_os = "macos")]
        {
            let no_sigpipe: libc::c_int = 1;
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                &no_sigpipe as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
}

#[cfg(unix)]
pub(crate) fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

#[cfg(unix)]
fn wait_poll(
    fd: libc::c_int,
    events: libc::c_short,
    deadline: Instant,
    timeout_ms: u64,
) -> Result<(), IpcError> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(IpcError::Timeout(timeout_ms));
        }
        let rem_ms = deadline
            .duration_since(now)
            .as_millis()
            .clamp(1, i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
        if rc > 0 {
            return Ok(());
        }
        if rc == 0 {
            return Err(IpcError::Timeout(timeout_ms));
        }
        let err = last_errno();
        if err == libc::EINTR {
            continue;
        }
        return Err(IpcError::ReadFailed(err));
    }
}
