use rusqlite::{Connection, OpenFlags};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum SqliteCell {
    Null,
    Int64(i64),
    Double(f64),
    Text(String),
}

impl SqliteCell {
    pub fn as_opt_string(&self) -> Option<String> {
        match self {
            SqliteCell::Null => None,
            SqliteCell::Text(s) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn as_opt_i64(&self) -> Option<i64> {
        match self {
            SqliteCell::Null => None,
            SqliteCell::Int64(v) => Some(*v),
            _ => None,
        }
    }
}

pub struct ReadOnlySqliteReader {
    pub path: String,
}

impl ReadOnlySqliteReader {
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }

    pub fn exists(&self) -> bool {
        Path::new(&self.path).exists()
    }

    pub fn table_exists(&self, table_name: &str) -> Result<bool, String> {
        let rows = self.query(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1;",
            &[table_name],
        )?;
        Ok(!rows.is_empty())
    }

    pub fn table_columns(&self, table_name: &str) -> Result<HashSet<String>, String> {
        let sanitized = table_name.replace('"', "");
        let rows = self.query(&format!("PRAGMA table_info(\"{sanitized}\");"), &[])?;
        let mut cols = HashSet::new();
        for row in rows {
            if let Some(SqliteCell::Text(name)) = row.get(1) {
                cols.insert(name.clone());
            }
        }
        Ok(cols)
    }

    pub fn query(&self, sql: &str, text_params: &[&str]) -> Result<Vec<Vec<SqliteCell>>, String> {
        if !self.exists() {
            return Ok(Vec::new());
        }
        match self.open_direct_readonly().and_then(|c| execute_query(&c, sql, text_params)) {
            Ok(rows) => Ok(rows),
            Err(_) => {
                let conn = self.open_immutable_readonly().map_err(|e| e.to_string())?;
                execute_query(&conn, sql, text_params).map_err(|e| e.to_string())
            }
        }
    }

    fn open_direct_readonly(&self) -> rusqlite::Result<Connection> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&self.path, flags)?;
        let _ = conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 1000;");
        Ok(conn)
    }

    fn open_immutable_readonly(&self) -> rusqlite::Result<Connection> {
        let encoded = self.path.replace('?', "%3F").replace('#', "%23");
        let uri = format!("file:{encoded}?mode=ro&immutable=1");
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let conn = Connection::open_with_flags(&uri, flags)?;
        let _ = conn.execute_batch("PRAGMA query_only = ON;");
        Ok(conn)
    }
}

fn execute_query(
    conn: &Connection,
    sql: &str,
    text_params: &[&str],
) -> rusqlite::Result<Vec<Vec<SqliteCell>>> {
    let mut stmt = conn.prepare(sql)?;
    let col_count = stmt.column_count();
    let param_refs: Vec<&dyn rusqlite::ToSql> =
        text_params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    let rows = stmt.query_map(param_refs.as_slice(), |row| {
        let mut cells = Vec::with_capacity(col_count);
        for i in 0..col_count {
            let val = match row.get_ref(i)? {
                rusqlite::types::ValueRef::Null => SqliteCell::Null,
                rusqlite::types::ValueRef::Integer(v) => SqliteCell::Int64(v),
                rusqlite::types::ValueRef::Real(v) => SqliteCell::Double(v),
                rusqlite::types::ValueRef::Text(b) => {
                    SqliteCell::Text(String::from_utf8_lossy(b).to_string())
                }
                rusqlite::types::ValueRef::Blob(_) => SqliteCell::Null,
            };
            cells.push(val);
        }
        Ok(cells)
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}
