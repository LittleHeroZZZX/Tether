use crate::adapters::types::{expand_tilde, home_directory};
use crate::ipc::protocol::IpcError;
use std::collections::HashMap;

pub struct SocketPathResolver;

impl SocketPathResolver {
    /// Darwin sockaddr_un.sun_path is 104 bytes including NUL terminator.
    pub const MAX_SUN_PATH_BYTES: usize = 103;

    pub fn resolve(path: Option<&str>) -> String {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::resolve_with_env(path, &env)
    }

    pub fn resolve_with_env(path: Option<&str>, env: &HashMap<String, String>) -> String {
        if let Some(explicit) = path.map(str::trim).filter(|s| !s.is_empty()) {
            return expand_tilde(explicit, env);
        }
        if let Some(env_path) = env
            .get("TETHER_SOCKET_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return expand_tilde(env_path, env);
        }
        home_directory(env)
            .join("Library/Application Support/Tether/tether.sock")
            .to_string_lossy()
            .to_string()
    }

    pub fn make_sockaddr_un(path: &str) -> Result<libc::sockaddr_un, IpcError> {
        let bytes = path.as_bytes();
        if bytes.is_empty() || bytes.len() > Self::MAX_SUN_PATH_BYTES {
            return Err(IpcError::SocketPathTooLong {
                path: path.to_string(),
                byte_count: bytes.len(),
                max_bytes: Self::MAX_SUN_PATH_BYTES,
            });
        }
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        #[cfg(target_os = "macos")]
        {
            addr.sun_len = std::mem::size_of::<libc::sockaddr_un>() as u8;
        }
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (i, &b) in bytes.iter().enumerate() {
            addr.sun_path[i] = b as libc::c_char;
        }
        Ok(addr)
    }
}
