use crate::storage::migrator::{DatabaseMigrator, Migration, StorageError};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct DatabasePathResolver;

impl DatabasePathResolver {
    pub fn expand_tilde(raw: &str, env: &HashMap<String, String>) -> String {
        if raw == "~" {
            return Self::home_dir(env).to_string_lossy().to_string();
        }
        if let Some(rest) = raw.strip_prefix("~/") {
            return Self::home_dir(env).join(rest).to_string_lossy().to_string();
        }
        raw.to_string()
    }

    pub fn home_dir(env: &HashMap<String, String>) -> PathBuf {
        if let Some(h) = env.get("HOME").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return PathBuf::from(h);
        }
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }

    pub fn is_in_memory_path(path: &str) -> bool {
        path == ":memory:" || path.starts_with("file::memory:")
    }

    pub fn resolve(path: Option<&str>, env: &HashMap<String, String>) -> String {
        if let Some(explicit) = path.map(str::trim).filter(|s| !s.is_empty()) {
            if Self::is_in_memory_path(explicit) {
                return explicit.to_string();
            }
            return Self::expand_tilde(explicit, env);
        }
        if let Some(env_path) = env
            .get("TETHER_DB_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            if Self::is_in_memory_path(env_path) {
                return env_path.to_string();
            }
            return Self::expand_tilde(env_path, env);
        }
        Self::home_dir(env)
            .join("Library/Application Support/Tether/tether.sqlite")
            .to_string_lossy()
            .to_string()
    }
}

pub struct SqliteDatabase {
    pub path: String,
    conn: Mutex<Connection>,
}

impl SqliteDatabase {
    pub fn open(path: Option<&str>) -> Result<Self, StorageError> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::open_with_env(path, &env, &DatabaseMigrator::default_migrations())
    }

    pub fn open_with_env(
        path: Option<&str>,
        env: &HashMap<String, String>,
        migrations: &[Migration],
    ) -> Result<Self, StorageError> {
        let resolved = DatabasePathResolver::resolve(path, env);
        let in_memory = DatabasePathResolver::is_in_memory_path(&resolved);

        if !in_memory {
            if let Some(parent) = Path::new(&resolved).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
        }

        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let mut conn = Connection::open_with_flags(&resolved, flags)?;

        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        if !in_memory {
            conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        } else {
            conn.execute_batch("PRAGMA journal_mode = MEMORY;")?;
        }

        DatabaseMigrator::migrate(&mut conn, migrations)?;

        Ok(Self {
            path: resolved,
            conn: Mutex::new(conn),
        })
    }

    pub fn with_conn<T, F>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StorageError>,
    {
        let mut guard = self.conn.lock().expect("sqlite mutex poisoned");
        f(&mut guard)
    }

    pub fn in_transaction<T, F>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StorageError>,
    {
        let mut guard = self.conn.lock().expect("sqlite mutex poisoned");
        let tx = guard.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let res = f(&tx)?;
        tx.commit()?;
        Ok(res)
    }
}
