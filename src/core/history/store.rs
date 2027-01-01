use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::names::{candidate_names, name_key};
use crate::core::model::Bubble;

use crate::core::policy;

pub const ECHO_WINDOW_MS: i64 = 10 * 60 * 1000;
pub const MAX_MEDIA: usize = 50 * 1024 * 1024;

/// `pending_replies.status` 的全部合法取值（与建表 CHECK 一致）。
const PENDING_STATUSES: &[&str] = &[
    "pending",
    "replied",
    "failed_explicit",
    "handoff",
    "unresolved",
];

/// `resolve_pending` 允许写入的终态（不含 `pending`）。
const PENDING_TERMINAL_STATUSES: &[&str] = &["replied", "failed_explicit", "handoff", "unresolved"];

pub const EXCLUDED_SEND: &[&str] = &[
    "superseded",
    "stopped_before_send",
    "skipped_by_rule",
    "generated",
    "preparing_media",
    "generating",
    "already_replied",
    "not_sent",
];

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn new_id(prefix: &str) -> String {
    format!(
        "{}{}",
        prefix,
        uuid::Uuid::new_v4().simple().to_string()[..16].to_lowercase()
    )
}

pub fn ensure_private_dir(path: impl AsRef<Path>) -> Result<PathBuf> {
    let p = path.as_ref();
    fs::create_dir_all(p)?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o700))?;
    Ok(p.to_path_buf())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let k: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() + 8) % 64 != 0 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, w_val) in w.iter_mut().take(16).enumerate() {
            *w_val = u32::from_be_bytes(chunk[i * 4..(i + 1) * 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut h_val = h[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h_val
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h_val = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(h_val);
    }
    h.iter()
        .map(|val| format!("{:08x}", val))
        .collect::<String>()
}

pub struct HistoryStore {
    root: PathBuf,
    conn: Arc<Mutex<Connection>>,
    unstable: Arc<Mutex<std::collections::HashMap<String, Vec<policy::Fingerprint>>>>,
}

impl Clone for HistoryStore {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            conn: Arc::clone(&self.conn),
            unstable: Arc::clone(&self.unstable),
        }
    }
}

pub const MIGRATIONS: &[(i64, &str)] = &[
    (
        1,
        r#"
CREATE TABLE contacts(
  contact_id TEXT PRIMARY KEY, account_id TEXT NOT NULL, kind TEXT NOT NULL,
  display_name TEXT NOT NULL, merged_into TEXT REFERENCES contacts(contact_id),
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE contact_names(
  id INTEGER PRIMARY KEY, contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  account_id TEXT NOT NULL, raw_name TEXT NOT NULL, name_key TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('config','alias','observed')),
  first_seen_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL,
  UNIQUE(contact_id, raw_name));
CREATE INDEX contact_names_key ON contact_names(account_id, name_key);
CREATE TABLE messages(
  message_id TEXT PRIMARY KEY, contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  account_id TEXT NOT NULL, seq INTEGER NOT NULL,
  direction TEXT NOT NULL CHECK(direction IN ('inbound','outbound')),
  sender TEXT NOT NULL CHECK(sender IN ('customer','bot','self_other')),
  kind TEXT NOT NULL, text TEXT NOT NULL, observed_at INTEGER NOT NULL,
  capture TEXT NOT NULL CHECK(capture IN ('live','baseline','rebaseline_gap','ambiguous','imported')),
  bubble_digest TEXT, send_key TEXT, media_id TEXT, batch_key TEXT, meta TEXT NOT NULL DEFAULT '{}');
CREATE UNIQUE INDEX messages_contact_seq ON messages(contact_id, seq);
CREATE INDEX messages_account_time ON messages(account_id, observed_at);
CREATE INDEX messages_send_key ON messages(send_key);
CREATE TABLE sends(
  send_key TEXT PRIMARY KEY, contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  status TEXT NOT NULL, reply_text TEXT NOT NULL, model TEXT NOT NULL DEFAULT '{}',
  echo_observed INTEGER NOT NULL DEFAULT 0, input_message_ids TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE media(
  media_id TEXT PRIMARY KEY, kind TEXT NOT NULL, filename TEXT, extension TEXT NOT NULL,
  size INTEGER NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE media_jobs(
  message_id TEXT PRIMARY KEY REFERENCES messages(message_id), contact_id TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('pending','done','failed','gone')),
  attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT, updated_at INTEGER NOT NULL);
CREATE TABLE contact_cursor(
  contact_id TEXT PRIMARY KEY REFERENCES contacts(contact_id),
  frame_fingerprints TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE merges(
  id INTEGER PRIMARY KEY, from_contact TEXT NOT NULL, into_contact TEXT NOT NULL,
  operator_note TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL, undone_at INTEGER);
CREATE VIRTUAL TABLE messages_fts USING fts5(text, content='messages', content_rowid='rowid', tokenize='trigram');
CREATE TRIGGER messages_fts_insert AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, text) VALUES (new.rowid, new.text); END;
CREATE TRIGGER messages_fts_update AFTER UPDATE OF text ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
  INSERT INTO messages_fts(rowid, text) VALUES (new.rowid, new.text); END;
"#,
    ),
    (
        2,
        r#"
CREATE INDEX messages_contact_time ON messages(contact_id, observed_at);
"#,
    ),
    (
        3,
        r#"
ALTER TABLE media ADD COLUMN understanding TEXT;
ALTER TABLE media ADD COLUMN understood_at INTEGER;
"#,
    ),
    (
        4,
        r#"
CREATE TABLE contact_names_new(
  id INTEGER PRIMARY KEY, contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  account_id TEXT NOT NULL, raw_name TEXT NOT NULL, name_key TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('config','alias','observed','addressbook')),
  first_seen_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL,
  UNIQUE(contact_id, raw_name));
INSERT INTO contact_names_new(id, contact_id, account_id, raw_name, name_key, source, first_seen_at, last_seen_at)
  SELECT id, contact_id, account_id, raw_name, name_key, source, first_seen_at, last_seen_at FROM contact_names;
DROP TABLE contact_names;
ALTER TABLE contact_names_new RENAME TO contact_names;
CREATE INDEX contact_names_key ON contact_names(account_id, name_key);

CREATE TABLE contact_profiles(
  contact_id TEXT PRIMARY KEY REFERENCES contacts(contact_id),
  account_id TEXT NOT NULL,
  wechat_id TEXT,
  category TEXT NOT NULL CHECK(category IN ('official','work','personal','group')),
  nickname TEXT NOT NULL,
  remark TEXT,
  region TEXT,
  source TEXT,
  added_on TEXT,
  common_groups INTEGER,
  enterprise TEXT,
  real_name TEXT,
  tags TEXT NOT NULL DEFAULT '[]',
  friend_permission TEXT,
  identity TEXT NOT NULL CHECK(identity IN ('strong','weak')),
  first_synced_at INTEGER NOT NULL,
  last_synced_at INTEGER NOT NULL,
  removed_at INTEGER
);
CREATE UNIQUE INDEX contact_profiles_account_wechat ON contact_profiles(account_id, wechat_id) WHERE wechat_id IS NOT NULL AND wechat_id != '';
CREATE INDEX contact_profiles_account_category ON contact_profiles(account_id, category);

CREATE TABLE contact_reviews(
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  reason TEXT NOT NULL,
  candidates TEXT NOT NULL DEFAULT '[]',
  profile TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  resolved_at INTEGER
);
CREATE INDEX contact_reviews_account ON contact_reviews(account_id);
"#,
    ),
    (
        5,
        r#"
CREATE TABLE brain_turns (
  account_id TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  snapshot_id TEXT NOT NULL,
  snapshot_json TEXT NOT NULL,
  input_message_ids TEXT NOT NULL,
  observation_json TEXT NOT NULL,
  decision_json TEXT,
  model_json TEXT NOT NULL DEFAULT '{}',
  send_key TEXT,
  execution_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(account_id, turn_id)
);
CREATE INDEX brain_turns_contact_time ON brain_turns(account_id, contact_id, created_at);
"#,
    ),
    // Older installations recorded version 5 before brain provenance existed.
    // Add an idempotent upgrade without rewriting an applied migration.
    (
        6,
        r#"
CREATE TABLE IF NOT EXISTS brain_turns (
  account_id TEXT NOT NULL,
  turn_id TEXT NOT NULL,
  contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  snapshot_id TEXT NOT NULL,
  snapshot_json TEXT NOT NULL,
  input_message_ids TEXT NOT NULL,
  observation_json TEXT NOT NULL,
  decision_json TEXT,
  model_json TEXT NOT NULL DEFAULT '{}',
  send_key TEXT,
  execution_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(account_id, turn_id)
);
CREATE INDEX IF NOT EXISTS brain_turns_contact_time ON brain_turns(account_id, contact_id, created_at);
"#,
    ),
    // Preserve both historical meanings of version 5; only supplement missing storage.
    (
        7,
        r#"
CREATE TABLE IF NOT EXISTS pending_replies(
  pending_id TEXT PRIMARY KEY,
  contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  account_id TEXT NOT NULL,
  bubble_digest TEXT NOT NULL,
  bubble_text TEXT NOT NULL,
  bubbles_json TEXT NOT NULL CHECK(json_valid(bubbles_json)),
  status TEXT NOT NULL CHECK(status IN ('pending','replied','failed_explicit','handoff','unresolved')),
  attempts INTEGER NOT NULL DEFAULT 0,
  last_error TEXT,
  first_seen_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS pending_open_once ON pending_replies(contact_id, bubble_digest, bubble_text) WHERE status='pending';
CREATE INDEX IF NOT EXISTS pending_open_idx ON pending_replies(contact_id, status, first_seen_at);
"#,
    ),
    (
        8,
        r#"
CREATE TABLE IF NOT EXISTS friend_memory_entries (
  entry_id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  contact_id TEXT NOT NULL REFERENCES contacts(contact_id),
  category TEXT NOT NULL CHECK(category IN ('preference','fact','agreement','communication','follow_up')),
  content TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  origin TEXT NOT NULL CHECK(origin IN ('auto','manual')),
  locked INTEGER NOT NULL DEFAULT 0 CHECK(locked IN (0,1)),
  confidence TEXT NOT NULL CHECK(confidence IN ('high','medium','low')),
  source_turn_ids TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(source_turn_ids)),
  source_message_ids TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(source_message_ids)),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  last_used_at INTEGER,
  version INTEGER NOT NULL DEFAULT 1,
  UNIQUE(account_id, role_id, contact_id, content_hash)
);
CREATE INDEX IF NOT EXISTS friend_memory_scope ON friend_memory_entries(account_id, role_id, contact_id, updated_at);

CREATE TABLE IF NOT EXISTS friend_memory_state (
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  contact_id TEXT NOT NULL,
  paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1)),
  epoch INTEGER NOT NULL DEFAULT 1,
  summarized_through_seq INTEGER NOT NULL DEFAULT 0,
  last_summary_at INTEGER,
  last_error TEXT,
  PRIMARY KEY(account_id, role_id, contact_id)
);

CREATE TABLE IF NOT EXISTS friend_memory_jobs (
  job_id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  contact_id TEXT NOT NULL,
  epoch INTEGER NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('pending','running','done','failed','discarded')),
  attempts INTEGER NOT NULL DEFAULT 0,
  available_at INTEGER NOT NULL,
  lease_until INTEGER,
  from_seq INTEGER NOT NULL,
  to_seq INTEGER NOT NULL,
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS friend_memory_one_open_job ON friend_memory_jobs(account_id, role_id, contact_id) WHERE state IN ('pending','running');
CREATE INDEX IF NOT EXISTS friend_memory_jobs_due ON friend_memory_jobs(state, available_at);

CREATE TABLE IF NOT EXISTS friend_memory_suppressions (
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  contact_id TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  mode TEXT NOT NULL CHECK(mode IN ('before_seq','permanent')),
  cutoff_seq INTEGER,
  created_at INTEGER NOT NULL,
  PRIMARY KEY(account_id, role_id, contact_id, content_hash)
);

CREATE TABLE IF NOT EXISTS friend_memory_audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  contact_id TEXT NOT NULL,
  entry_id TEXT,
  operation TEXT NOT NULL,
  actor TEXT NOT NULL,
  outcome TEXT NOT NULL,
  at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS friend_memory_agents (
  account_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  auto_summarize INTEGER NOT NULL DEFAULT 0 CHECK(auto_summarize IN (0,1)),
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(account_id, role_id)
);

CREATE TABLE IF NOT EXISTS friend_memory_moves (
  merge_id INTEGER NOT NULL,
  entry_id TEXT NOT NULL,
  from_contact TEXT NOT NULL,
  into_contact TEXT NOT NULL,
  PRIMARY KEY(merge_id, entry_id)
);
"#,
    ),
];

fn connect(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;
         PRAGMA secure_delete=ON;",
    )?;
    Ok(conn)
}

pub(crate) fn canonical_conn(conn: &Connection, mut contact_id: String) -> Result<String> {
    let mut seen = HashSet::new();
    while !seen.contains(&contact_id) {
        seen.insert(contact_id.clone());
        let row: Option<Option<String>> = conn
            .query_row(
                "SELECT merged_into FROM contacts WHERE contact_id = ?",
                [&contact_id],
                |r| r.get(0),
            )
            .optional()?;
        match row {
            Some(Some(merged)) => {
                contact_id = merged;
            }
            _ => return Ok(contact_id),
        }
    }
    bail!("merge cycle")
}

fn account_of_conn(conn: &Connection, contact_id: &str) -> Result<String> {
    let account: String = conn.query_row(
        "SELECT account_id FROM contacts WHERE contact_id=?",
        [contact_id],
        |r| r.get(0),
    )?;
    Ok(account)
}

fn family_conn(conn: &Connection, contact_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT contact_id FROM contacts")?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);

    let canonical_target = canonical_conn(conn, contact_id.to_string())?;
    let mut result = Vec::new();
    for id in ids {
        if canonical_conn(conn, id.clone())? == canonical_target {
            result.push(id);
        }
    }
    Ok(result)
}

/// 两个微信号是否只差 ≤2 个字符（编辑距离）：用于区分"识别错字"和"另一个人"。
fn wechat_ids_close(a: &str, b: &str) -> bool {
    if a == b {
        return false;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if (a.len() as i64 - b.len() as i64).abs() > 2 {
        return false;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()] <= 2
}

fn _owners_conn(
    conn: &Connection,
    account_id: &str,
    key: &str,
    sources: &[&str],
    follow_merge: bool,
) -> Result<HashSet<String>> {
    let marks = sources.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT DISTINCT contact_id FROM contact_names WHERE account_id=? AND name_key=? AND source IN ({})",
        marks
    );
    let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
    params_vec.push(&account_id);
    params_vec.push(&key);
    for s in sources {
        params_vec.push(s);
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
        r.get::<_, String>(0)
    })?;
    let mut raw_owners = HashSet::new();
    for r in rows {
        raw_owners.insert(r?);
    }
    drop(stmt);

    if follow_merge {
        let mut resolved = HashSet::new();
        for o in raw_owners {
            resolved.insert(canonical_conn(conn, o)?);
        }
        Ok(resolved)
    } else {
        Ok(raw_owners)
    }
}

fn _name_with_conn(
    conn: &Connection,
    contact_id: &str,
    account_id: &str,
    raw: &str,
    source: &str,
    stamp: i64,
) -> Result<()> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT source FROM contact_names WHERE contact_id=? AND raw_name=?",
            params![contact_id, raw],
            |r| r.get(0),
        )
        .optional()?;

    if let Some(existing_source) = existing {
        // 一个联系人的同一个名字只有一行、只记一个来源：来源只能升级不能降级。
        // （原来"后来的覆盖前面的"：通讯录同步登记同名时把"允许名单"来源抹掉，
        //   按允许名单就再也找不到这个人、又新建一条空联系人。）
        let rank = |s: &str| match s {
            "config" => 3,
            "alias" => 2,
            "addressbook" => 1,
            _ => 0, // observed
        };
        let keep = if rank(source) > rank(&existing_source) {
            source.to_string()
        } else {
            existing_source
        };
        conn.execute(
            "UPDATE contact_names SET source=?, last_seen_at=? WHERE contact_id=? AND raw_name=?",
            params![keep, stamp, contact_id, raw],
        )?;
    } else {
        conn.execute(
            "INSERT INTO contact_names(contact_id,account_id,raw_name,name_key,source,first_seen_at,last_seen_at) VALUES(?,?,?,?,?,?,?)",
            params![contact_id, account_id, raw, name_key(raw), source, stamp, stamp],
        )?;
    }
    Ok(())
}

impl HistoryStore {
    pub fn open(state_dir: impl AsRef<Path>) -> Result<Self> {
        let root = ensure_private_dir(state_dir.as_ref().join("history"))?;
        let db_path = root.join("history.sqlite3");
        if !db_path.exists() {
            // Never truncate: another process may create the database between the check and open.
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .mode(0o600)
                .open(&db_path)?;
            drop(file);
        }
        fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600))?;

        let conn = connect(&db_path)?;
        let store = Self {
            root,
            conn: Arc::new(Mutex::new(conn)),
            unstable: Arc::new(Mutex::new(std::collections::HashMap::new())),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn connection(&self) -> Arc<Mutex<Connection>> {
        Arc::clone(&self.conn)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    pub fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)",
            [],
        )?;
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
        let applied: HashSet<i64> = stmt
            .query_map([], |row| row.get(0))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        for &(version, sql) in MIGRATIONS {
            if applied.contains(&version) {
                continue;
            }
            conn.execute("BEGIN IMMEDIATE", [])?;
            let res: Result<()> = (|| {
                conn.execute_batch(sql)?;
                conn.execute(
                    "INSERT INTO schema_migrations(version, applied_at) VALUES (?, ?)",
                    params![version, now_ms()],
                )?;
                Ok(())
            })();
            match res {
                Ok(_) => {
                    conn.execute("COMMIT", [])?;
                }
                Err(e) => {
                    let _ = conn.execute("ROLLBACK", []);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    // Contacts -----------------------------------------------------------------

    pub fn canonical(&self, contact_id: String) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        canonical_conn(&conn, contact_id)
    }

    pub fn ensure_contact(
        &self,
        account_id: &str,
        entry: &Value,
        follow_merge: bool,
    ) -> Result<String> {
        let names = candidate_names(entry);
        let recipient = entry
            .get("recipient")
            .and_then(|v| v.as_str())
            .context("missing recipient in entry")?;
        let kind = entry
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("private");

        let conn = self.conn.lock().unwrap();
        let mut owners = HashSet::new();
        for n in &names {
            let set = _owners_conn(
                &conn,
                account_id,
                &name_key(n),
                &["config", "alias"],
                follow_merge,
            )?;
            for cid in set {
                let same_kind: bool = conn.query_row(
                    "SELECT kind=? FROM contacts WHERE contact_id=?",
                    params![kind, cid],
                    |r| r.get(0),
                )?;
                if same_kind {
                    owners.insert(cid);
                }
            }
        }
        // 通讯录先建档时没有 config/alias；仅复用同种会话且仍有效的唯一身份。
        if owners.is_empty() {
            for n in &names {
                for cid in _owners_conn(&conn, account_id, &name_key(n), &["addressbook"], true)? {
                    let eligible: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM contacts c JOIN contact_profiles p ON p.contact_id=c.contact_id WHERE c.contact_id=? AND c.kind=? AND p.removed_at IS NULL AND p.category!='official')",
                        params![cid, kind], |r| r.get(0),
                    )?;
                    if eligible {
                        owners.insert(cid);
                    }
                }
            }
        }

        if owners.len() > 1 {
            let mut canonical_owners = HashSet::new();
            for o in &owners {
                canonical_owners.insert(canonical_conn(&conn, o.clone())?);
            }
            if canonical_owners.len() == 1 {
                owners = canonical_owners;
            } else {
                bail!("names of {:?} belong to different contacts", recipient);
            }
        }

        let stamp = now_ms();
        let contact_id = if let Some(existing) = owners.into_iter().next() {
            conn.execute(
                "UPDATE contacts SET display_name=?, updated_at=? WHERE contact_id=?
                 AND display_name<>? AND NOT EXISTS (SELECT 1 FROM contact_profiles p
                 WHERE p.contact_id=contacts.contact_id AND p.identity='strong')",
                params![recipient, stamp, existing, recipient],
            )?;
            existing
        } else {
            let cid = new_id("c_");
            conn.execute(
                "INSERT INTO contacts VALUES(?,?,?,?,NULL,?,?)",
                params![cid, account_id, kind, recipient, stamp, stamp],
            )?;
            cid
        };

        for (index, raw) in names.iter().enumerate() {
            let source = if index == 0 { "config" } else { "alias" };
            _name_with_conn(&conn, &contact_id, account_id, raw, source, stamp)?;
        }

        Ok(contact_id)
    }

    /// None means that a known identity cannot safely be targeted. Never search
    /// a stale remark after a strong profile has acquired a new display name.
    pub(crate) fn chat_titles(
        &self,
        account: &str,
        cid: &str,
        configured: Vec<String>,
    ) -> Result<Option<Vec<String>>> {
        let conn = self.conn.lock().unwrap();
        let profile: Option<(String, bool)> = conn
            .query_row(
                "SELECT COALESCE(NULLIF(trim(remark),''),nickname), removed_at IS NOT NULL
             FROM contact_profiles WHERE account_id=? AND contact_id=? AND identity='strong'
             AND category='personal' AND length(trim(wechat_id))>0",
                params![account, cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((title, removed)) = profile else {
            return Ok(Some(configured));
        };
        if removed
            || title.trim().is_empty()
            || title.chars().count() > 64
            || title.chars().any(char::is_control)
        {
            return Ok(None);
        }
        let owners = _owners_conn(
            &conn,
            account,
            &name_key(&title),
            &["addressbook", "config", "alias"],
            true,
        )?;
        if owners.len() != 1 || !owners.contains(cid) {
            return Ok(None);
        }
        Ok(Some(vec![title]))
    }

    pub fn resolve(&self, account_id: &str, raw_name: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let owners = _owners_conn(
            &conn,
            account_id,
            &name_key(raw_name),
            &["config", "alias", "addressbook"],
            true,
        )?;
        if owners.len() == 1 {
            Ok(owners.into_iter().next())
        } else {
            Ok(None)
        }
    }

    pub fn account_of(&self, contact_id: &str) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        account_of_conn(&conn, contact_id)
    }

    pub fn observe_name(&self, contact_id: &str, raw_name: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let account_id = account_of_conn(&conn, contact_id)?;
        let stamp = now_ms();
        let key = name_key(raw_name);
        let known: bool = conn
            .query_row(
                "SELECT 1 FROM contact_names WHERE contact_id=? AND name_key=? AND source IN ('config','alias')",
                params![contact_id, key],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);

        _name_with_conn(&conn, contact_id, &account_id, raw_name, "observed", stamp)?;
        Ok(known)
    }

    pub fn merge(&self, from_id: &str, into_id: &str, note: &str) -> Result<i64> {
        let mut conn = self.conn.lock().unwrap();
        if canonical_conn(&conn, into_id.to_string())? == from_id || from_id == into_id {
            bail!("cannot merge a contact into itself");
        }
        let tx = rusqlite::Transaction::new_unchecked(
            &mut conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let stamp = now_ms();
        tx.execute(
            "UPDATE contacts SET merged_into=?, updated_at=? WHERE contact_id=?",
            params![into_id, stamp, from_id],
        )?;
        tx.execute(
            "INSERT INTO merges(from_contact,into_contact,operator_note,created_at) VALUES(?,?,?,?)",
            params![from_id, into_id, note, stamp],
        )?;
        let merge_id = tx.last_insert_rowid();
        // Friend memory follows the merged contact; duplicate facts stay once on the target.
        let entries: Vec<(String, String, String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT entry_id, account_id, role_id, content_hash FROM friend_memory_entries WHERE contact_id=?",
            )?;
            let rows = stmt.query_map(params![from_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (entry_id, account, role, hash) in entries {
            let duplicate: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM friend_memory_entries WHERE account_id=? AND role_id=? AND contact_id=? AND content_hash=?)",
                    params![account, role, into_id, hash],
                    |r| r.get(0),
                )?;
            if duplicate {
                tx.execute(
                    "DELETE FROM friend_memory_entries WHERE entry_id=?",
                    params![entry_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE friend_memory_entries SET contact_id=? WHERE entry_id=?",
                    params![into_id, entry_id],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO friend_memory_moves(merge_id, entry_id, from_contact, into_contact) VALUES(?,?,?,?)",
                    params![merge_id, entry_id, from_id, into_id],
                )?;
            }
        }
        let states: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT account_id, role_id FROM friend_memory_state WHERE contact_id=?",
            )?;
            let rows = stmt.query_map(params![from_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (account, role) in states {
            let target: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM friend_memory_state WHERE account_id=? AND role_id=? AND contact_id=?)",
                params![account, role, into_id],
                |r| r.get(0),
            )?;
            if target {
                tx.execute(
                    "DELETE FROM friend_memory_state WHERE account_id=? AND role_id=? AND contact_id=?",
                    params![account, role, from_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE friend_memory_state SET contact_id=? WHERE account_id=? AND role_id=? AND contact_id=?",
                    params![into_id, account, role, from_id],
                )?;
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO friend_memory_suppressions(account_id, role_id, contact_id, content_hash, mode, cutoff_seq, created_at)
             SELECT account_id, role_id, ?, content_hash, mode, cutoff_seq, created_at
             FROM friend_memory_suppressions WHERE contact_id=?",
            params![into_id, from_id],
        )?;
        tx.execute(
            "DELETE FROM friend_memory_suppressions WHERE contact_id=?",
            params![from_id],
        )?;
        tx.execute(
            "UPDATE friend_memory_jobs SET state='discarded', lease_until=NULL, updated_at=? WHERE contact_id=? AND state IN ('pending','running')",
            params![stamp, from_id],
        )?;
        tx.commit()?;
        Ok(merge_id)
    }

    pub fn unmerge(&self, merge_id: i64) -> Result<()> {
        let stamp = now_ms();
        let mut conn = self.conn.lock().unwrap();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT from_contact, into_contact FROM merges WHERE id=? AND undone_at IS NULL",
                params![merge_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (from, into) = match row {
            Some(v) => v,
            None => bail!("unknown or already undone merge"),
        };
        let tx = rusqlite::Transaction::new_unchecked(
            &mut conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        tx.execute(
            "UPDATE contacts SET merged_into=NULL, updated_at=? WHERE contact_id=?",
            params![stamp, from],
        )?;
        tx.execute(
            "UPDATE merges SET undone_at=? WHERE id=?",
            params![stamp, merge_id],
        )?;
        let moved: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT m.entry_id, e.account_id FROM friend_memory_moves m
                 JOIN friend_memory_entries e ON e.entry_id=m.entry_id
                 WHERE m.merge_id=? AND e.contact_id=?",
            )?;
            let rows = stmt.query_map(params![merge_id, into], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (entry_id, _account) in moved {
            let conflict: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM friend_memory_entries e1 JOIN friend_memory_entries e2 ON e1.account_id=e2.account_id AND e1.role_id=e2.role_id AND e1.content_hash=e2.content_hash WHERE e1.entry_id=? AND e2.contact_id=?)",
                params![entry_id, from],
                |r| r.get(0),
            )?;
            if conflict {
                tx.execute(
                    "DELETE FROM friend_memory_entries WHERE entry_id=?",
                    params![entry_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE friend_memory_entries SET contact_id=? WHERE entry_id=?",
                    params![from, entry_id],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM friend_memory_moves WHERE merge_id=?",
            params![merge_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    // Messages -----------------------------------------------------------------

    pub fn record_bot_reply(
        &self,
        contact_id: &str,
        send_key: &str,
        reply_text: &str,
        status: &str,
        model: &Value,
        input_message_ids: &[String],
        observed_at: Option<i64>,
        capture: Option<&str>,
    ) -> Result<String> {
        let guard = self.conn.lock().unwrap();
        let conn =
            rusqlite::Transaction::new_unchecked(&guard, rusqlite::TransactionBehavior::Immediate)?;
        let saved: Option<(String, String)> = conn
            .query_row(
                "SELECT contact_id, reply_text FROM sends WHERE send_key=?",
                params![send_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let stamp = now_ms();
        let reply = if let Some((saved_contact, saved_reply)) = saved {
            if saved_contact != contact_id {
                bail!("send_key belongs to another contact");
            }
            saved_reply
        } else {
            let model_json = serde_json::to_string(model)?;
            let inputs_json = serde_json::to_string(input_message_ids)?;
            conn.execute(
                "INSERT INTO sends VALUES(?,?,?,?,?,0,?,?,?)",
                params![
                    send_key,
                    contact_id,
                    status,
                    reply_text,
                    model_json,
                    inputs_json,
                    stamp,
                    stamp
                ],
            )?;
            reply_text.to_string()
        };
        let existing: Option<String> = conn
            .query_row(
                "SELECT message_id FROM messages WHERE send_key=? AND sender='bot'",
                params![send_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(mid) = existing {
            conn.commit()?;
            return Ok(mid);
        }

        let cap = capture.unwrap_or("live");
        let account_id = account_of_conn(&conn, contact_id)?;
        let message_id = new_id("m_");
        conn.execute(
            "INSERT INTO messages(message_id,contact_id,account_id,seq,direction,sender,kind,text,observed_at,capture,send_key,meta)
             VALUES(?1,?2,?3,(SELECT COALESCE(MAX(seq),0)+1 FROM messages WHERE contact_id=?2),?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                message_id,
                contact_id,
                account_id,
                "outbound",
                "bot",
                "text",
                reply,
                observed_at.unwrap_or(stamp),
                cap,
                send_key,
                "{}",
            ],
        )?;
        conn.commit()?;
        Ok(message_id)
    }

    // Brain Turns ---------------------------------------------------------------

    pub fn record_brain_turn_snapshot(
        &self,
        account_id: &str,
        turn_id: &str,
        contact_id: &str,
        snapshot_id: &str,
        snapshot: &Value,
        input_message_ids: &[String],
        observation: &Value,
    ) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        let conn =
            rusqlite::Transaction::new_unchecked(&guard, rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT snapshot_id FROM brain_turns WHERE account_id=? AND turn_id=?",
                params![account_id, turn_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing_snap_id) = existing {
            if existing_snap_id != snapshot_id {
                bail!("integrity_mismatch");
            }
            return Ok(());
        }
        let now = now_ms();
        conn.execute(
            "INSERT INTO brain_turns(account_id, turn_id, contact_id, snapshot_id, snapshot_json, input_message_ids, observation_json, decision_json, model_json, send_key, execution_json, created_at, updated_at) VALUES(?,?,?,?,?,?,?,NULL,'{}',NULL,'{}',?,?)",
            params![
                account_id,
                turn_id,
                contact_id,
                snapshot_id,
                serde_json::to_string(snapshot)?,
                serde_json::to_string(input_message_ids)?,
                serde_json::to_string(observation)?,
                now,
                now,
            ],
        )?;
        conn.commit()?;
        Ok(())
    }

    pub fn update_brain_turn_decision(
        &self,
        account_id: &str,
        turn_id: &str,
        decision: &Value,
        model: &Value,
        send_key: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        conn.execute(
            "UPDATE brain_turns SET decision_json=?, model_json=?, send_key=?, updated_at=? WHERE account_id=? AND turn_id=?",
            params![
                serde_json::to_string(decision)?,
                serde_json::to_string(model)?,
                send_key,
                now,
                account_id,
                turn_id,
            ],
        )?;
        Ok(())
    }

    pub fn update_brain_turn_execution(
        &self,
        account_id: &str,
        turn_id: &str,
        execution: &Value,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        conn.execute(
            "UPDATE brain_turns SET execution_json=?, updated_at=? WHERE account_id=? AND turn_id=?",
            params![
                serde_json::to_string(execution)?,
                now,
                account_id,
                turn_id,
            ],
        )?;
        Ok(())
    }

    pub fn get_brain_turn_detail(&self, account_id: &str, turn_id: &str) -> Result<Option<Value>> {
        let conn = self.conn.lock().unwrap();
        let table_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='brain_turns')",
            [],
            |r| r.get(0),
        ).unwrap_or(false);
        if !table_exists {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT account_id, turn_id, contact_id, snapshot_id, snapshot_json, input_message_ids, observation_json, decision_json, model_json, send_key, execution_json, created_at, updated_at FROM brain_turns WHERE account_id=? AND turn_id=?"
        )?;
        let mut rows = stmt.query(params![account_id, turn_id])?;
        if let Some(row) = rows.next()? {
            let snap_str: String = row.get(4)?;
            let snap_json: Value = serde_json::from_str(&snap_str).unwrap_or(Value::Null);
            let input_ids_str: String = row.get(5)?;
            let input_ids: Value = serde_json::from_str(&input_ids_str).unwrap_or(json!([]));
            let obs_str: String = row.get(6)?;
            let obs_json: Value = serde_json::from_str(&obs_str).unwrap_or(Value::Null);
            let dec_str: Option<String> = row.get(7)?;
            let dec_json: Option<Value> = dec_str.and_then(|s| serde_json::from_str(&s).ok());
            let model_str: String = row.get(8)?;
            let model_json: Value = serde_json::from_str(&model_str).unwrap_or(json!({}));
            let send_key: Option<String> = row.get(9)?;
            let exec_str: String = row.get(10)?;
            let exec_json: Value = serde_json::from_str(&exec_str).unwrap_or(json!({}));
            let created_at: i64 = row.get(11)?;
            let updated_at: i64 = row.get(12)?;
            Ok(Some(json!({
                "account_id": row.get::<_, String>(0)?,
                "turn_id": row.get::<_, String>(1)?,
                "contact_id": row.get::<_, String>(2)?,
                "snapshot_id": row.get::<_, String>(3)?,
                "snapshot": snap_json,
                "input_message_ids": input_ids,
                "observation": obs_json,
                "decision": dec_json,
                "model": model_json,
                "send_key": send_key,
                "execution": exec_json,
                "created_at": created_at,
                "updated_at": updated_at,
            })))
        } else {
            Ok(None)
        }
    }

    pub fn update_send(
        &self,
        send_key: &str,
        status: &str,
        echo_observed: Option<bool>,
    ) -> Result<()> {
        let stamp = now_ms();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE sends SET status=?, updated_at=? WHERE send_key=?",
            params![status, stamp, send_key],
        )?;
        if let Some(echo) = echo_observed {
            conn.execute(
                "UPDATE sends SET echo_observed=? WHERE send_key=?",
                params![if echo { 1 } else { 0 }, send_key],
            )?;
        }
        Ok(())
    }

    pub fn send(&self, send_key: &str) -> Result<Option<Value>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT send_key, contact_id, status, reply_text, model, echo_observed, input_message_ids, created_at, updated_at FROM sends WHERE send_key=?",
                params![send_key],
                |r| {
                    Ok(json!({
                        "send_key": r.get::<_, String>(0)?,
                        "contact_id": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "reply_text": r.get::<_, String>(3)?,
                        "model": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(Value::Null),
                        "echo_observed": r.get::<_, i64>(5)? != 0,
                        "input_message_ids": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(Value::Null),
                        "created_at": r.get::<_, i64>(7)?,
                        "updated_at": r.get::<_, i64>(8)?,
                    }))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn import_message(
        &self,
        contact_id: &str,
        bubble: &Bubble,
        observed_at: i64,
        batch_key: &str,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let inbound = bubble.direction == "inbound_visual";
        let direction = if inbound { "inbound" } else { "outbound" };
        let sender = if inbound { "customer" } else { "self_other" };
        let kind = bubble.kind.as_deref().unwrap_or("text");
        let account_id = account_of_conn(&conn, contact_id)?;
        let message_id = new_id("m_");
        let meta_json = serde_json::to_string(&bubble.extra)?;
        conn.execute(
            "INSERT INTO messages(message_id,contact_id,account_id,seq,direction,sender,kind,text,observed_at,capture,bubble_digest,batch_key,meta)
             VALUES(?1,?2,?3,(SELECT COALESCE(MAX(seq),0)+1 FROM messages WHERE contact_id=?2),?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                message_id,
                contact_id,
                account_id,
                direction,
                sender,
                kind,
                bubble.text,
                observed_at,
                "imported",
                bubble.digest,
                batch_key,
                meta_json,
            ],
        )?;
        Ok(message_id)
    }

    pub fn replied_after(
        &self,
        contact_id: &str,
        message_ids: &[String],
        exclude_send_key: Option<&str>,
    ) -> Result<bool> {
        if message_ids.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let marks = message_ids
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let sql_max = format!(
            "SELECT MAX(seq) FROM messages WHERE message_id IN ({})",
            marks
        );
        let params_ids: Vec<&dyn rusqlite::ToSql> = message_ids
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let last: Option<i64> = conn
            .query_row(&sql_max, rusqlite::params_from_iter(params_ids), |r| {
                r.get(0)
            })
            .optional()?
            .flatten();

        let last_seq = match last {
            Some(s) => s,
            None => return Ok(false),
        };

        let exc_marks = EXCLUDED_SEND
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT 1 FROM messages m LEFT JOIN sends s ON s.send_key=m.send_key
             WHERE m.contact_id=? AND m.seq>? AND m.direction='outbound'
             AND (m.sender!='bot' OR (
                 s.status IS NOT NULL AND s.status NOT IN ({})
                 AND EXISTS (SELECT 1 FROM json_each(s.input_message_ids) input
                             WHERE input.value IN ({}))
             ))
             AND (m.send_key IS NULL OR m.send_key IS NOT ?) LIMIT 1",
            exc_marks, marks
        );
        let mut q_params: Vec<&dyn rusqlite::ToSql> = Vec::new();
        q_params.push(&contact_id);
        q_params.push(&last_seq);
        for s in EXCLUDED_SEND {
            q_params.push(s);
        }
        // A bot reply only covers the inputs recorded for that send, even if its
        // outbound bubble appears after a newer customer's message.
        for id in message_ids {
            q_params.push(id);
        }
        q_params.push(&exclude_send_key);

        let row: Option<i64> = conn
            .query_row(&sql, rusqlite::params_from_iter(q_params), |r| r.get(0))
            .optional()?;
        Ok(row.is_some())
    }

    pub fn family(&self, contact_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        family_conn(&conn, contact_id)
    }

    pub fn recent_context(
        &self,
        contact_id: &str,
        limit: usize,
        exclude_ids: &HashSet<String>,
    ) -> Result<Vec<Value>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let conn = self.conn.lock().unwrap();
        let family = family_conn(&conn, contact_id)?;
        let family_marks = family.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let exc_marks = EXCLUDED_SEND
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT m.message_id, m.sender, m.text, d.kind, d.filename, d.understanding, d.path
             FROM messages m
             LEFT JOIN sends s ON s.send_key=m.send_key
             LEFT JOIN media d ON d.media_id=m.media_id
             WHERE m.contact_id IN ({})
             AND NOT (m.sender='bot' AND s.status IN ({}))
             ORDER BY m.observed_at DESC, m.rowid DESC",
            family_marks, exc_marks
        );
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
        for f in &family {
            params_vec.push(f);
        }
        for e in EXCLUDED_SEND {
            params_vec.push(e);
        }

        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(params_vec))?;

        let mut picked = Vec::new();
        while let Some(row) = rows.next()? {
            let message_id: String = row.get(0)?;
            if exclude_ids.contains(&message_id) {
                continue;
            }
            let sender: String = row.get(1)?;
            let text: String = row.get(2)?;
            let kind: Option<String> = row.get(3)?;
            let filename: Option<String> = row.get(4)?;
            let understanding: Option<String> = row.get(5)?;
            let path: Option<String> = row.get(6)?;

            let role = if sender == "customer" {
                "user"
            } else {
                "assistant"
            };
            let mut item = json!({
                "role": role,
                "text": text,
            });
            if let Some(k) = kind {
                let abs_path = path.map(|p| {
                    self.root
                        .join("media")
                        .join(p)
                        .to_string_lossy()
                        .to_string()
                });
                item["media"] = json!({
                    "kind": k,
                    "filename": filename,
                    "understanding": understanding,
                    "path": abs_path,
                });
            }
            picked.push(item);
            if picked.len() == limit {
                break;
            }
        }
        picked.reverse();
        Ok(picked)
    }

    pub fn set_understanding(&self, media_id: &str, text: &str) -> Result<()> {
        let stamp = now_ms();
        let truncated: String = text.chars().take(1000).collect();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE media SET understanding=?, understood_at=? WHERE media_id=?",
            params![truncated, stamp, media_id],
        )?;
        Ok(())
    }

    pub fn attach_media(
        &self,
        message_id: &str,
        source_path: impl AsRef<Path>,
        kind: &str,
        filename: Option<&str>,
        source: &str,
        max_bytes: Option<usize>,
    ) -> Result<String> {
        let limit = max_bytes.unwrap_or(MAX_MEDIA);
        let data = fs::read(source_path.as_ref())?;
        if data.len() > limit {
            let mb = limit / (1024 * 1024);
            let unit = if limit % (1024 * 1024) == 0 {
                format!("{}MB", mb)
            } else {
                format!("{} bytes", limit)
            };
            bail!("media larger than {}", unit);
        }

        let digest = sha256_hex(&data);

        let raw_ext = filename
            .or_else(|| source_path.as_ref().file_name().and_then(|f| f.to_str()))
            .and_then(|n| Path::new(n).extension().and_then(|e| e.to_str()))
            .unwrap_or("bin")
            .trim_start_matches('.');
        let extension = if raw_ext.is_empty() {
            "bin".to_string()
        } else {
            raw_ext.to_lowercase().chars().take(10).collect::<String>()
        };

        let media_root = ensure_private_dir(self.root.join("media"))?;
        let sub_dir = ensure_private_dir(media_root.join(&digest[..2]))?;
        let target = sub_dir.join(format!("{}.{}", digest, extension));
        if !target.exists() {
            let tmp_name = format!(
                "{}.{}.tmp",
                target.file_name().unwrap().to_string_lossy(),
                uuid::Uuid::new_v4().simple()
            );
            let tmp_path = sub_dir.join(tmp_name);
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp_path)?;
            use std::io::Write;
            file.write_all(&data)?;
            drop(file);
            fs::rename(tmp_path, &target)?;
        }

        let rel_path = target
            .strip_prefix(&media_root)
            .unwrap_or(&target)
            .to_string_lossy()
            .to_string();

        let stamp = now_ms();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO media(media_id,kind,filename,extension,size,source,path,created_at) VALUES(?,?,?,?,?,?,?,?)",
            params![digest, kind, filename, extension, data.len() as i64, source, rel_path, stamp],
        )?;
        conn.execute(
            "UPDATE messages SET media_id=? WHERE message_id=?",
            params![digest, message_id],
        )?;
        Ok(digest)
    }

    pub fn next_media_job(&self, contact_id: &str) -> Result<Option<Value>> {
        let stamp = now_ms();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT message_id, contact_id, status, attempts, last_error, updated_at
             FROM media_jobs WHERE contact_id=? AND status='pending' ORDER BY updated_at",
        )?;
        let mut rows = stmt.query(params![contact_id])?;
        while let Some(row) = rows.next()? {
            let attempts: i64 = row.get(3)?;
            let updated_at: i64 = row.get(5)?;
            let backoff = 30_000i64 * (1i64 << attempts.min(30));
            if attempts == 0 || stamp - updated_at >= backoff {
                return Ok(Some(json!({
                    "message_id": row.get::<_, String>(0)?,
                    "contact_id": row.get::<_, String>(1)?,
                    "status": row.get::<_, String>(2)?,
                    "attempts": attempts,
                    "last_error": row.get::<_, Option<String>>(4)?,
                    "updated_at": updated_at,
                })));
            }
        }
        Ok(None)
    }

    pub fn finish_media_job(
        &self,
        message_id: &str,
        status: &str,
        error: Option<&str>,
    ) -> Result<()> {
        if !matches!(status, "done" | "failed" | "gone") {
            bail!("invalid media job status");
        }
        let stamp = now_ms();
        let conn = self.conn.lock().unwrap();
        if status == "failed" {
            let prev_attempts: i64 = conn.query_row(
                "SELECT attempts FROM media_jobs WHERE message_id=?",
                params![message_id],
                |r| r.get::<_, i64>(0),
            )?;
            let attempts = prev_attempts + 1;
            let final_status = if attempts >= 3 { "failed" } else { "pending" };
            conn.execute(
                "UPDATE media_jobs SET status=?, attempts=?, last_error=?, updated_at=? WHERE message_id=?",
                params![final_status, attempts, error, stamp, message_id],
            )?;
        } else {
            conn.execute(
                "UPDATE media_jobs SET status=?, last_error=?, updated_at=? WHERE message_id=?",
                params![status, error, stamp, message_id],
            )?;
        }
        Ok(())
    }

    pub fn has_pending_media(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM media_jobs WHERE status='pending' LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    // Pending Replies ----------------------------------------------------------

    // Scope the pending index to individual local messages. The original visual digest
    // remains in bubbles_json. Legacy batches without local IDs retain occurrence order.
    pub(crate) fn pending_keys(bubbles: &[Bubble]) -> Vec<String> {
        let mut counts = std::collections::HashMap::new();
        bubbles
            .iter()
            .map(|b| {
                if let Some(id) = b.extra.get("_local_message_id").and_then(Value::as_str) {
                    return format!("message:{id}");
                }
                let count = counts.entry((&b.digest, &b.text)).or_insert(0usize);
                *count += 1;
                if *count == 1 {
                    b.digest.clone()
                } else {
                    format!("repeat:{}:{}", *count, b.digest)
                }
            })
            .collect()
    }

    /// 把一批入站气泡落进待回复队列（“不漏回” P0 的持久化半边）。
    ///
    /// 每条 bubble 单独一行，`bubbles_json` 保存该单条的 JSON 数组，进程重启后
    /// 由 [`HistoryStore::open_pending`] 原样取回。`pending_id` 形如 `p_...`。
    /// 新消息用历史实例标识区分同文气泡，旧数据仍可按原摘要恢复。已有相同键时忽略该
    /// 条（唯一索引 `pending_open_once` + `INSERT OR IGNORE`），因此重复处理同一
    /// 帧是幂等的；返回实际新建的 `pending_id`（按输入顺序）。
    ///
    /// 不做任何业务判断，也不替调用方建档：`contact_id` 必须已由
    /// `ensure_contact`/`upsert_profile` 建立。未知 contact 返回明确错误
    /// (`unknown contact ...`)，`contacts(contact_id)` 外键仍作为第二重兜底。
    /// 这与本文件其它写入 API（`record_frame`/`record_bot_reply`/`import_message`）
    /// 的约定一致。
    ///
    /// 整个调用在一个事务内完成：要么整批写入，要么都不写。
    pub fn enqueue_pending(
        &self,
        contact_id: &str,
        account_id: &str,
        bubbles: &[Bubble],
        first_seen_at: i64,
    ) -> Result<Vec<String>> {
        if bubbles.is_empty() {
            return Ok(Vec::new());
        }
        let guard = self.conn.lock().unwrap();
        let conn = guard.unchecked_transaction()?;
        let known: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM contacts WHERE contact_id=?)",
            params![contact_id],
            |r| r.get(0),
        )?;
        if !known {
            bail!("unknown contact {contact_id}: call ensure_contact before enqueue_pending");
        }

        let mut created = Vec::new();
        for (bubble, key) in bubbles.iter().zip(Self::pending_keys(bubbles)) {
            let pending_id = new_id("p_");
            // 单条存成数组：恢复时可直接反序列化成 Vec<Bubble>，调用方不需要
            // 知道“单条为什么也是数组”。
            let bubbles_json = serde_json::to_string(&[bubble])?;
            let changed = conn.execute(
                "INSERT OR IGNORE INTO pending_replies(
                     pending_id, contact_id, account_id, bubble_digest, bubble_text,
                     bubbles_json, status, attempts, last_error, first_seen_at, updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'pending',0,NULL,?7,?7)",
                params![
                    pending_id,
                    contact_id,
                    account_id,
                    key,
                    bubble.text,
                    bubbles_json,
                    first_seen_at
                ],
            )?;
            if changed == 1 {
                created.push(pending_id);
            }
        }
        conn.commit()?;
        Ok(created)
    }

    // A later verified echo can settle only this dispatch's original input IDs.
    pub(crate) fn confirm_late_echo(&self, cid: &str, key: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE pending_replies SET status='replied',last_error=NULL,updated_at=?
             WHERE contact_id=? AND status='unresolved'
               AND json_extract(bubbles_json,'$[0]._local_message_id') IN (
                SELECT i.value FROM sends s, json_each(s.input_message_ids) i
                WHERE s.contact_id=? AND s.send_key=? AND s.echo_observed=1
                  AND s.status='triggered')",
            params![now_ms(), cid, cid, key],
        )?;
        Ok(())
    }

    /// 把该 contact 下 digest 命中且仍为 `pending` 的行置为终态。
    ///
    /// `status` 只能是 `replied` / `failed_explicit` / `handoff` / `unresolved`；
    /// 其它值返回错误且不触碰任何行。命中行 `attempts` 加一、`last_error` 写入
    /// `error`（`None` 清空）、`updated_at` 置为当前时间；已终态的行不会被再次
    /// 改写，所以重复调用是幂等的（第二次返回 0）。返回实际更新行数。
    pub fn resolve_pending(
        &self,
        contact_id: &str,
        digests: &[String],
        status: &str,
        error: Option<&str>,
    ) -> Result<usize> {
        if !PENDING_TERMINAL_STATUSES.contains(&status) {
            bail!(
                "invalid pending reply status {status:?}: expected one of {PENDING_TERMINAL_STATUSES:?}"
            );
        }
        if digests.is_empty() {
            return Ok(0);
        }
        let marks = digests.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "UPDATE pending_replies
                SET status=?, attempts=attempts+1, last_error=?, updated_at=?
              WHERE contact_id=? AND status='pending' AND bubble_digest IN ({marks})"
        );
        let stamp = now_ms();
        let mut sql_params: Vec<&dyn rusqlite::ToSql> = vec![&status, &error, &stamp, &contact_id];
        for digest in digests {
            sql_params.push(digest);
        }
        let conn = self.conn.lock().unwrap();
        let updated = conn.execute(&sql, rusqlite::params_from_iter(sql_params))?;
        Ok(updated)
    }

    /// 取该 contact 未结项（`status='pending'`）的气泡，按
    /// 同毫秒按插入顺序，避免随机 UUID 打乱连续消息。按首次观察时间升序，最多 `limit` 行。
    ///
    /// 每项含 `pending_id`、`bubbles`（解析后的 [`Bubble`] 数组，
    /// 通常只有一条）、`first_seen_at`、`attempts`，另附 `contact_id`、
    /// `account_id`、`bubble_digest`、`bubble_text`、`status`、`last_error`、
    /// `updated_at`，方便恢复路径直接复用。
    pub fn open_pending(&self, contact_id: &str, limit: usize) -> Result<Vec<Value>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT pending_id, account_id, bubble_digest, bubble_text, bubbles_json,
                    status, attempts, last_error, first_seen_at, updated_at
               FROM pending_replies
              WHERE contact_id=? AND status='pending'
              ORDER BY first_seen_at, rowid
              LIMIT ?",
        )?;
        let mut rows = stmt.query(params![contact_id, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let pending_id: String = row.get(0)?;
            let bubbles_json: String = row.get(4)?;
            let bubbles: Vec<Bubble> = serde_json::from_str(&bubbles_json).with_context(|| {
                format!("pending_replies {pending_id} has invalid bubbles_json")
            })?;
            out.push(json!({
                "pending_id": pending_id,
                "contact_id": contact_id,
                "account_id": row.get::<_, String>(1)?,
                "bubble_digest": bubbles.first().map(|b| &b.digest),
                "bubble_text": row.get::<_, String>(3)?,
                "bubbles": serde_json::to_value(&bubbles)?,
                "status": row.get::<_, String>(5)?,
                "attempts": row.get::<_, i64>(6)?,
                "last_error": row.get::<_, Option<String>>(7)?,
                "first_seen_at": row.get::<_, i64>(8)?,
                "updated_at": row.get::<_, i64>(9)?,
            }));
        }
        Ok(out)
    }

    /// 待回复队列指标，供 health/监控使用。
    ///
    /// 返回 `{"open": n, "oldest_ms": Option<i64>, "by_status": {...}}`：
    /// `open` 是 `status='pending'` 行数，`oldest_ms` 是其中最老的
    /// `first_seen_at`（无未结项时是 JSON null），`by_status` 包含
    /// `pending` 与 4 个终态键（没有行也补 0）。`contact_id=None` 汇总全库。
    pub fn pending_summary(&self, contact_id: Option<&str>) -> Result<Value> {
        let conn = self.conn.lock().unwrap();
        let (open, oldest_ms): (i64, Option<i64>) = if let Some(cid) = contact_id {
            conn.query_row(
                "SELECT COUNT(*), MIN(first_seen_at) FROM pending_replies
                  WHERE contact_id=? AND status='pending'",
                params![cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
        } else {
            conn.query_row(
                "SELECT COUNT(*), MIN(first_seen_at) FROM pending_replies
                  WHERE status='pending'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
        };

        let mut by_status = serde_json::Map::new();
        for status in PENDING_STATUSES {
            by_status.insert((*status).to_string(), json!(0));
        }
        let mut counts: Vec<(String, i64)> = Vec::new();
        if let Some(cid) = contact_id {
            let mut stmt = conn.prepare(
                "SELECT status, COUNT(*) FROM pending_replies WHERE contact_id=? GROUP BY status",
            )?;
            let mapped = stmt.query_map(params![cid], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in mapped {
                counts.push(row?);
            }
        } else {
            let mut stmt =
                conn.prepare("SELECT status, COUNT(*) FROM pending_replies GROUP BY status")?;
            let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in mapped {
                counts.push(row?);
            }
        }
        for (status, count) in counts {
            by_status.insert(status, json!(count));
        }

        Ok(json!({
            "open": open,
            "oldest_ms": oldest_ms,
            "by_status": by_status,
        }))
    }

    // Record Frame -------------------------------------------------------------

    pub fn record_frame(
        &self,
        contact_id: &str,
        frame: &Value,
        batch_key: Option<&str>,
        baseline_meta: Option<&Value>,
        pair_imported: bool,
    ) -> Result<Vec<Value>> {
        let raw_bubbles = frame
            .get("bubbles")
            .and_then(|v| v.as_array())
            .context("frame missing bubbles")?;
        let current_bubbles: Vec<Bubble> =
            serde_json::from_value(Value::Array(raw_bubbles.clone()))?;

        let guard = self.conn.lock().unwrap();
        let conn = guard.unchecked_transaction()?;
        let cursor_row: Option<String> = conn
            .query_row(
                "SELECT frame_fingerprints FROM contact_cursor WHERE contact_id=?",
                params![contact_id],
                |r| r.get(0),
            )
            .optional()?;

        let mut stored_fps: Option<Vec<Value>> = None;
        if let Some(ref text) = cursor_row {
            stored_fps = serde_json::from_str(text).ok();
        }

        if let Some(ref stored) = stored_fps {
            if stored
                .iter()
                .any(|x| x.as_array().map(|a| a.len() == 2).unwrap_or(false))
            {
                // v1 fingerprint reset
                let current_fps: Vec<policy::Fingerprint> =
                    current_bubbles.iter().map(policy::fingerprint).collect();
                let fps_json = serde_json::to_string(&current_fps)?;
                conn.execute(
                    "UPDATE contact_cursor SET frame_fingerprints=?, updated_at=? WHERE contact_id=?",
                    params![fps_json, now_ms(), contact_id],
                )?;
                conn.commit()?;
                return Ok(vec![]);
            }
        }

        let plan: Vec<(Bubble, &'static str, Value)>;
        let mut current_reconciled = current_bubbles.clone();

        if let Some(stored) = stored_fps {
            let mut previous: Vec<Bubble> = Vec::new();
            for item in &stored {
                if let Some(arr) = item.as_array() {
                    let dir = arr
                        .get(0)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let dig = arr
                        .get(1)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let ph = arr.get(2).and_then(|v| v.as_str()).map(|s| s.to_string());
                    previous.push(Bubble {
                        text: "".to_string(),
                        digest: dig,
                        direction: dir,
                        kind: None,
                        media_id: None,
                        phash: ph,
                        filename: None,
                        sender: None,
                        transfer_pending: None,
                        image_source: None,
                        x: None,
                        y: None,
                        width: None,
                        height: None,
                        extra: serde_json::Map::new(),
                    });
                }
            }
            current_reconciled = policy::reconcile(&previous, &current_bubbles);
            let seen: Vec<policy::Fingerprint> =
                current_reconciled.iter().map(policy::fingerprint).collect();

            match policy::new_bubbles(&previous, &current_reconciled) {
                Ok(new_b) => {
                    self.unstable.lock().unwrap().remove(contact_id);
                    plan = new_b.into_iter().map(|b| (b, "live", json!({}))).collect();
                }
                Err(policy::ContinuityError::AmbiguousAnchor { certain }) => {
                    let mut unstable_guard = self.unstable.lock().unwrap();
                    if unstable_guard.get(contact_id) != Some(&seen) {
                        unstable_guard.insert(contact_id.to_string(), seen);
                        return Ok(vec![]);
                    }
                    unstable_guard.remove(contact_id);

                    let old_fps: Vec<policy::Fingerprint> =
                        previous.iter().map(policy::fingerprint).collect();
                    let mut max_k = 1;
                    for k in 1..=old_fps.len().min(seen.len()) {
                        if old_fps[old_fps.len() - k..] == seen[..k] {
                            max_k = k;
                        }
                    }
                    let end = current_reconciled.len() - certain.len();
                    let mut p = Vec::new();
                    if max_k <= end && end <= current_reconciled.len() {
                        for b in &current_reconciled[max_k..end] {
                            p.push((
                                b.clone(),
                                "ambiguous",
                                json!({"note": "repeat count uncertain"}),
                            ));
                        }
                    }
                    for b in certain {
                        p.push((b, "live", json!({})));
                    }
                    plan = p;
                }
                Err(policy::ContinuityError::ContinuityGap) => {
                    let mut unstable_guard = self.unstable.lock().unwrap();
                    if unstable_guard.get(contact_id) != Some(&seen) {
                        unstable_guard.insert(contact_id.to_string(), seen);
                        return Ok(vec![]);
                    }
                    unstable_guard.remove(contact_id);
                    plan = current_reconciled
                        .iter()
                        .map(|b| (b.clone(), "rebaseline_gap", json!({"may_duplicate": true})))
                        .collect();
                }
            }
        } else {
            let meta = baseline_meta.cloned().unwrap_or(json!({}));
            plan = current_bubbles
                .into_iter()
                .map(|b| (b, "baseline", meta.clone()))
                .collect();
        }

        let mut rows = Vec::new();
        for (bubble, capture, meta) in plan {
            if let Some(row) = self._append(
                &conn,
                contact_id,
                &bubble,
                capture,
                meta,
                batch_key,
                pair_imported,
            )? {
                rows.push(row);
            }
        }

        let final_fps: Vec<policy::Fingerprint> =
            current_reconciled.iter().map(policy::fingerprint).collect();
        let fps_json = serde_json::to_string(&final_fps)?;
        let stamp = now_ms();
        conn.execute(
            "INSERT INTO contact_cursor VALUES(?,?,?)
             ON CONFLICT(contact_id) DO UPDATE SET frame_fingerprints=excluded.frame_fingerprints, updated_at=excluded.updated_at",
            params![contact_id, fps_json, stamp],
        )?;
        conn.commit()?;
        Ok(rows)
    }

    fn _append(
        &self,
        conn: &Connection,
        contact_id: &str,
        bubble: &Bubble,
        capture: &str,
        meta: Value,
        batch_key: Option<&str>,
        pair_imported: bool,
    ) -> Result<Option<Value>> {
        let inbound = bubble.direction == "inbound_visual";
        if !inbound && self._pair_echo_conn(conn, contact_id, bubble, pair_imported)? {
            return Ok(None);
        }

        let direction = if inbound { "inbound" } else { "outbound" };
        let sender = if inbound { "customer" } else { "self_other" };
        let kind = bubble.kind.as_deref().unwrap_or("text");

        let account_id = account_of_conn(conn, contact_id)?;
        let message_id = new_id("m_");

        let mut meta_map = match meta {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        if let Ok(Value::Object(b_obj)) = serde_json::to_value(bubble) {
            for (k, v) in b_obj {
                if !matches!(k.as_str(), "text" | "digest" | "direction") && !v.is_null() {
                    meta_map.insert(k, v);
                }
            }
        }
        let meta_json = serde_json::to_string(&meta_map)?;

        let seq: i64 = conn.query_row(
            "INSERT INTO messages(message_id,contact_id,account_id,seq,direction,sender,kind,text,observed_at,capture,bubble_digest,batch_key,meta)
             VALUES(?1,?2,?3,(SELECT COALESCE(MAX(seq),0)+1 FROM messages WHERE contact_id=?2),?4,?5,?6,?7,?8,?9,?10,?11,?12) RETURNING seq",
            params![
                message_id,
                contact_id,
                account_id,
                direction,
                sender,
                kind,
                bubble.text,
                now_ms(),
                capture,
                bubble.digest,
                batch_key,
                meta_json,
            ],
            |r| r.get(0),
        )?;

        if kind == "file" {
            conn.execute(
                "INSERT INTO media_jobs(message_id,contact_id,status,attempts,updated_at) VALUES(?,?,'pending',0,0)",
                params![message_id, contact_id],
            )?;
        }

        Ok(Some(json!({
            "message_id": message_id,
            "seq": seq,
            "direction": direction,
            "sender": sender,
            "capture": capture,
            "text": bubble.text,
            "kind": kind,
            "bubble": serde_json::to_value(bubble)?,
        })))
    }

    fn _pair_echo_conn(
        &self,
        conn: &Connection,
        contact_id: &str,
        bubble: &Bubble,
        pair_imported: bool,
    ) -> Result<bool> {
        // Rebaselining can observe an already-claimed bot bubble again. Check
        // before pairing so it neither becomes self_other nor claims another
        // pending bot reply with identical text. Manual repeats remain distinct.
        let already_claimed: bool = conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM (
                     SELECT sender, bubble_digest FROM messages
                     WHERE contact_id=? ORDER BY seq DESC LIMIT 200
                 ) WHERE sender='bot' AND bubble_digest=?
             )",
            params![contact_id, bubble.digest],
            |r| r.get(0),
        )?;
        if already_claimed {
            return Ok(true);
        }

        let (window_clause, cutoff): (&str, i64) = if pair_imported {
            ("(m.capture='imported')", 0)
        } else {
            (
                "(m.capture != 'imported' AND s.created_at >= ?)",
                now_ms() - ECHO_WINDOW_MS,
            )
        };
        let sql = format!(
            "SELECT m.message_id, s.send_key, s.reply_text FROM messages m JOIN sends s ON s.send_key=m.send_key
             WHERE m.contact_id=? AND m.sender='bot' AND m.bubble_digest IS NULL AND s.status IN ('triggered','unknown')
             AND {} ORDER BY m.seq DESC",
            window_clause
        );

        let mut stmt = conn.prepare(&sql)?;
        let mut rows: Vec<(String, String, String)> = Vec::new();
        if pair_imported {
            let mapped = stmt.query_map(params![contact_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for r in mapped {
                rows.push(r?);
            }
        } else {
            let mapped = stmt.query_map(params![contact_id, cutoff], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for r in mapped {
                rows.push(r?);
            }
        }
        drop(stmt);

        for (index, (message_id, send_key, reply)) in rows.into_iter().enumerate() {
            if policy::echo_matches(&bubble.text, &reply)
                || (index == 0 && similar(&bubble.text, &reply, 0.85))
            {
                conn.execute(
                    "UPDATE messages SET bubble_digest=? WHERE message_id=?",
                    params![bubble.digest, message_id],
                )?;
                conn.execute(
                    "UPDATE sends SET echo_observed=1, updated_at=? WHERE send_key=?",
                    params![now_ms(), send_key],
                )?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn match_recent_inbound(
        &self,
        contact_id: &str,
        bubbles: &[Bubble],
    ) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT message_id, bubble_digest, meta FROM messages WHERE contact_id=? AND direction='inbound' ORDER BY seq DESC LIMIT 200",
        )?;
        let rows: Vec<(String, Option<String>, String)> = stmt
            .query_map(params![contact_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        let mut found = Vec::new();
        let mut used = HashSet::new();

        for bubble in bubbles.iter().rev() {
            for (message_id, digest, meta_str) in &rows {
                if used.contains(message_id) || digest.as_deref() != Some(&bubble.digest) {
                    continue;
                }
                let meta_val: Value = serde_json::from_str(meta_str).unwrap_or(Value::Null);
                let stored_phash = meta_val.get("phash").and_then(|v| v.as_str());
                if let (Some(b_phash), Some(s_phash)) = (bubble.phash.as_deref(), stored_phash) {
                    if let Ok(dist) = policy::phash_distance(s_phash, b_phash) {
                        if dist > policy::PHASH_TOLERANCE {
                            continue;
                        }
                    }
                }
                used.insert(message_id.clone());
                found.push(message_id.clone());
                break;
            }
        }
        found.reverse();
        Ok(found)
    }

    pub fn upsert_profile(
        &self,
        account_id: &str,
        p: &ProfileInput,
        now_ms: i64,
    ) -> Result<UpsertOutcome> {
        let guard = self.conn.lock().unwrap();
        let transaction = guard.unchecked_transaction()?;
        let outcome = Self::upsert_profile_with_conn(&transaction, account_id, p, now_ms)?;
        transaction.commit()?;
        Ok(outcome)
    }

    fn upsert_profile_with_conn(
        conn: &Connection,
        account_id: &str,
        p: &ProfileInput,
        now_ms: i64,
    ) -> Result<UpsertOutcome> {
        let clean_wechat_id = p
            .wechat_id
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let clean_nickname = p.nickname.trim();
        let clean_remark = p
            .remark
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let category = &p.category;
        let identity = if clean_wechat_id.is_some() {
            "strong"
        } else {
            "weak"
        };
        let tags_json = serde_json::to_string(&p.tags).unwrap_or_else(|_| "[]".to_string());
        let disp_name = clean_remark.unwrap_or(clean_nickname);
        let kind = if category == "group" {
            "group"
        } else {
            "private"
        };

        let record_review = |reason: &str, candidates: &[String]| -> Result<()> {
            let cand_json = serde_json::to_string(candidates).unwrap_or_else(|_| "[]".to_string());
            let prof_json = serde_json::to_string(p).unwrap_or_else(|_| "{}".to_string());
            // 同一待确认情况每次同步都会再遇到：已有未处理的同样记录就不再写
            let exists: bool = conn
                .query_row(
                    "SELECT 1 FROM contact_reviews WHERE account_id=? AND reason=? AND candidates=? AND profile=? AND resolved_at IS NULL",
                    params![account_id, reason, cand_json, prof_json],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if exists {
                return Ok(());
            }
            conn.execute(
                "INSERT INTO contact_reviews(account_id, reason, candidates, profile, created_at, resolved_at) VALUES(?, ?, ?, ?, ?, NULL)",
                params![account_id, reason, cand_json, prof_json, now_ms],
            )?;
            Ok(())
        };

        let write_names = |target_cid: &str| -> Result<()> {
            _name_with_conn(
                &conn,
                target_cid,
                account_id,
                clean_nickname,
                "addressbook",
                now_ms,
            )?;
            if let Some(r) = clean_remark {
                if r != clean_nickname {
                    _name_with_conn(&conn, target_cid, account_id, r, "addressbook", now_ms)?;
                }
            }
            Ok(())
        };

        let update_profile_row = |target_cid: &str| -> Result<()> {
            conn.execute(
                "UPDATE contacts SET display_name=?, updated_at=? WHERE contact_id=?",
                params![disp_name, now_ms, target_cid],
            )?;
            conn.execute(
                r#"UPDATE contact_profiles SET
                    category=?, wechat_id=?, nickname=?, remark=?, region=?, source=?,
                    added_on=?, common_groups=?, enterprise=?, real_name=?, tags=?,
                    friend_permission=?, identity=?, last_synced_at=?, removed_at=NULL
                   WHERE contact_id=?"#,
                params![
                    category,
                    clean_wechat_id,
                    clean_nickname,
                    clean_remark,
                    p.region.as_deref(),
                    p.source.as_deref(),
                    p.added_on.as_deref(),
                    p.common_groups,
                    p.enterprise.as_deref(),
                    p.real_name.as_deref(),
                    tags_json,
                    p.friend_permission.as_deref(),
                    identity,
                    now_ms,
                    target_cid,
                ],
            )?;
            write_names(target_cid)?;
            Ok(())
        };

        let insert_profile_row = |target_cid: &str, is_new_contact: bool| -> Result<()> {
            if is_new_contact {
                conn.execute(
                    "INSERT INTO contacts(contact_id, account_id, kind, display_name, merged_into, created_at, updated_at) VALUES(?,?,?,?,NULL,?,?)",
                    params![target_cid, account_id, kind, disp_name, now_ms, now_ms],
                )?;
            } else {
                conn.execute(
                    "UPDATE contacts SET display_name=?, updated_at=? WHERE contact_id=?",
                    params![disp_name, now_ms, target_cid],
                )?;
            }
            conn.execute(
                r#"INSERT INTO contact_profiles(
                    contact_id, account_id, wechat_id, category, nickname, remark, region, source,
                    added_on, common_groups, enterprise, real_name, tags, friend_permission,
                    identity, first_synced_at, last_synced_at, removed_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)"#,
                params![
                    target_cid,
                    account_id,
                    clean_wechat_id,
                    category,
                    clean_nickname,
                    clean_remark,
                    p.region.as_deref(),
                    p.source.as_deref(),
                    p.added_on.as_deref(),
                    p.common_groups,
                    p.enterprise.as_deref(),
                    p.real_name.as_deref(),
                    tags_json,
                    p.friend_permission.as_deref(),
                    identity,
                    now_ms,
                    now_ms,
                ],
            )?;
            write_names(target_cid)?;
            Ok(())
        };

        if let Some(wid) = clean_wechat_id {
            let existing_by_wxid: Option<String> = conn
                .query_row(
                    "SELECT contact_id FROM contact_profiles WHERE account_id=? AND wechat_id=?",
                    params![account_id, wid],
                    |r| r.get(0),
                )
                .optional()?;

            if let Some(cid) = existing_by_wxid {
                update_profile_row(&cid)?;
                return Ok(UpsertOutcome::Updated(cid));
            }

            let mut candidate_cids = HashSet::new();
            for name in [Some(clean_nickname), clean_remark].into_iter().flatten() {
                let owners = _owners_conn(
                    &conn,
                    account_id,
                    &name_key(name),
                    &["config", "alias", "observed", "addressbook"],
                    true,
                )?;
                for cid in owners {
                    let same_kind: bool = conn.query_row("SELECT c.kind=? AND NOT EXISTS(SELECT 1 FROM contact_profiles p WHERE p.contact_id=c.contact_id AND p.category!=?) FROM contacts c WHERE c.contact_id=?", params![kind, category, cid], |r| r.get(0))?;
                    if same_kind {
                        candidate_cids.insert(cid);
                    }
                }
            }
            let mut candidates: Vec<String> = candidate_cids.into_iter().collect();
            candidates.sort();

            // 同名的已有联系人分三类：
            // - 微信号与本次仅差 ≤2 个字符：更像识别错字 → 待确认，不覆盖；
            // - 微信号明显不同：是另一个人（微信号是强身份），不影响本次建档；
            // - 没有资料/微信号（只在聊天里见过）：可能就是本人。
            let mut near = Vec::new();
            let mut unprofiled = Vec::new();
            let mut distinct = 0usize;
            for cid in &candidates {
                let prof_wxid: Option<Option<String>> = conn
                    .query_row(
                        "SELECT wechat_id FROM contact_profiles WHERE contact_id=?",
                        params![cid],
                        |r| r.get(0),
                    )
                    .optional()?;
                match prof_wxid.flatten().filter(|w| !w.trim().is_empty()) {
                    Some(old) if wechat_ids_close(&old, wid) => near.push(cid.clone()),
                    Some(_) => distinct += 1,
                    None => unprofiled.push(cid.clone()),
                }
            }

            if !near.is_empty() {
                record_review("wechat_id_conflict", &near)?;
                return Ok(UpsertOutcome::NeedsReview {
                    reason: "wechat_id_conflict".to_string(),
                    candidates: near,
                });
            }
            if unprofiled.len() > 1 || (unprofiled.len() == 1 && distinct > 0) {
                // 聊天记录该归谁说不清：不自动归属
                record_review("ambiguous_name", &candidates)?;
                return Ok(UpsertOutcome::NeedsReview {
                    reason: "ambiguous_name".to_string(),
                    candidates,
                });
            }
            if let Some(target_cid) = unprofiled.into_iter().next() {
                let has_profile: bool = conn
                    .query_row(
                        "SELECT 1 FROM contact_profiles WHERE contact_id=?",
                        params![&target_cid],
                        |_| Ok(true),
                    )
                    .optional()?
                    .unwrap_or(false);
                if has_profile {
                    update_profile_row(&target_cid)?;
                } else {
                    insert_profile_row(&target_cid, false)?;
                }
                return Ok(UpsertOutcome::Updated(target_cid));
            }

            let cid = new_id("c_");
            insert_profile_row(&cid, true)?;
            Ok(UpsertOutcome::Created(cid))
        } else {
            // 没被标记删除的排在前面：同名记录有多条时优先认在通讯录里的
            let mut stmt = conn.prepare(
                "SELECT contact_id, enterprise FROM contact_profiles WHERE account_id=? AND category=? AND nickname=? AND (wechat_id IS NULL OR wechat_id='') ORDER BY removed_at IS NOT NULL, last_synced_at DESC"
            )?;
            let weak_rows = stmt
                .query_map(params![account_id, category, clean_nickname], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .filter_map(Result::ok)
                .collect::<Vec<_>>();
            drop(stmt);

            // 企业名比较只看汉字、字母、数字（实机：两次识别只差末尾一个标点）
            let ent_key = |e: &str| -> String {
                e.chars()
                    .filter(|c| c.is_alphanumeric())
                    .flat_map(|c| c.to_lowercase())
                    .collect()
            };
            let input_ent = p
                .enterprise
                .as_deref()
                .map(ent_key)
                .filter(|k| !k.is_empty());
            let matched_weak = weak_rows.into_iter().find(|(_, ent)| {
                match (
                    &input_ent,
                    ent.as_deref().map(ent_key).filter(|k| !k.is_empty()),
                ) {
                    (Some(e1), Some(e2)) => *e1 == e2,
                    (None, None) => true,
                    _ => false,
                }
            });

            if let Some((cid, _)) = matched_weak {
                update_profile_row(&cid)?;
                return Ok(UpsertOutcome::Updated(cid));
            }

            let mut candidate_cids = HashSet::new();
            for name in [Some(clean_nickname), clean_remark].into_iter().flatten() {
                let owners = _owners_conn(
                    &conn,
                    account_id,
                    &name_key(name),
                    &["config", "alias", "observed", "addressbook"],
                    true,
                )?;
                for cid in owners {
                    let same_kind: bool = conn.query_row("SELECT c.kind=? AND NOT EXISTS(SELECT 1 FROM contact_profiles p WHERE p.contact_id=c.contact_id AND p.category!=?) FROM contacts c WHERE c.contact_id=?", params![kind, category, cid], |r| r.get(0))?;
                    if same_kind {
                        candidate_cids.insert(cid);
                    }
                }
            }
            // 没有微信号时按名字只能认"还没有通讯录资料"的联系人（如聊天里出现过的人）。已有资料的同名者
            // 上面按"同名同企业"没对上，就是另一个人（实机：两个同名不同企业的企业微信联系人被并成一条）。
            candidate_cids.retain(|cid| {
                !conn
                    .query_row(
                        "SELECT 1 FROM contact_profiles WHERE contact_id=?",
                        params![cid],
                        |_| Ok(true),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .unwrap_or(false)
            });

            if candidate_cids.len() > 1 {
                let mut candidates: Vec<String> = candidate_cids.into_iter().collect();
                candidates.sort();
                record_review("ambiguous_name", &candidates)?;
                return Ok(UpsertOutcome::NeedsReview {
                    reason: "ambiguous_name".to_string(),
                    candidates,
                });
            }

            if candidate_cids.len() == 1 {
                let target_cid = candidate_cids.into_iter().next().unwrap();
                let has_profile: bool = conn
                    .query_row(
                        "SELECT 1 FROM contact_profiles WHERE contact_id=?",
                        params![&target_cid],
                        |_| Ok(true),
                    )
                    .optional()?
                    .unwrap_or(false);

                if has_profile {
                    update_profile_row(&target_cid)?;
                } else {
                    insert_profile_row(&target_cid, false)?;
                }
                return Ok(UpsertOutcome::Updated(target_cid));
            }

            let cid = new_id("c_");
            insert_profile_row(&cid, true)?;
            Ok(UpsertOutcome::Created(cid))
        }
    }

    pub fn mark_missing(
        &self,
        account_id: &str,
        category: &str,
        seen_contact_ids: &[String],
        now_ms: i64,
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        if seen_contact_ids.is_empty() {
            let count = conn.execute(
                "UPDATE contact_profiles SET removed_at=? WHERE account_id=? AND category=? AND removed_at IS NULL",
                params![now_ms, account_id, category],
            )?;
            return Ok(count);
        }
        let marks = seen_contact_ids
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "UPDATE contact_profiles SET removed_at=? WHERE account_id=? AND category=? AND removed_at IS NULL AND contact_id NOT IN ({})",
            marks
        );
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
        params_vec.push(&now_ms);
        params_vec.push(&account_id);
        params_vec.push(&category);
        for id in seen_contact_ids {
            params_vec.push(id);
        }
        let count = conn.execute(&sql, rusqlite::params_from_iter(params_vec))?;
        Ok(count)
    }

    pub fn list_profiles(&self, account_id: &str, category: Option<&str>) -> Result<Vec<Value>> {
        let conn = self.conn.lock().unwrap();
        let map_row = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
            let tags_str: String = r.get(12)?;
            let tags_val: Value = serde_json::from_str(&tags_str).unwrap_or_else(|_| json!([]));
            Ok(json!({
                "contact_id": r.get::<_, String>(0)?,
                "account_id": r.get::<_, String>(1)?,
                "wechat_id": r.get::<_, Option<String>>(2)?,
                "category": r.get::<_, String>(3)?,
                "nickname": r.get::<_, String>(4)?,
                "remark": r.get::<_, Option<String>>(5)?,
                "region": r.get::<_, Option<String>>(6)?,
                "source": r.get::<_, Option<String>>(7)?,
                "added_on": r.get::<_, Option<String>>(8)?,
                "common_groups": r.get::<_, Option<i64>>(9)?,
                "enterprise": r.get::<_, Option<String>>(10)?,
                "real_name": r.get::<_, Option<String>>(11)?,
                "tags": tags_val,
                "friend_permission": r.get::<_, Option<String>>(13)?,
                "identity": r.get::<_, String>(14)?,
                "first_synced_at": r.get::<_, i64>(15)?,
                "last_synced_at": r.get::<_, i64>(16)?,
                "removed_at": r.get::<_, Option<i64>>(17)?,
            }))
        };

        let mut list = Vec::new();
        if let Some(cat) = category {
            let mut stmt = conn.prepare(
                "SELECT contact_id, account_id, wechat_id, category, nickname, remark, region, source, added_on, common_groups, enterprise, real_name, tags, friend_permission, identity, first_synced_at, last_synced_at, removed_at FROM contact_profiles WHERE account_id=? AND category=? ORDER BY first_synced_at ASC"
            )?;
            let rows = stmt.query_map(params![account_id, cat], map_row)?;
            for row in rows {
                list.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT contact_id, account_id, wechat_id, category, nickname, remark, region, source, added_on, common_groups, enterprise, real_name, tags, friend_permission, identity, first_synced_at, last_synced_at, removed_at FROM contact_profiles WHERE account_id=? ORDER BY first_synced_at ASC"
            )?;
            let rows = stmt.query_map(params![account_id], map_row)?;
            for row in rows {
                list.push(row?);
            }
        }
        Ok(list)
    }

    pub fn pending_reviews(&self, account_id: &str) -> Result<Vec<Value>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, reason, candidates, profile, created_at FROM contact_reviews WHERE account_id=? AND resolved_at IS NULL ORDER BY id ASC"
        )?;
        let rows = stmt.query_map([account_id], |r| {
            let cands_str: String = r.get(3)?;
            let prof_str: String = r.get(4)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "account_id": r.get::<_, String>(1)?,
                "reason": r.get::<_, String>(2)?,
                "candidates": serde_json::from_str::<Value>(&cands_str).unwrap_or_else(|_| json!([])),
                "profile": serde_json::from_str::<Value>(&prof_str).unwrap_or_else(|_| json!({})),
                "created_at": r.get::<_, i64>(5)?,
            }))
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }
}

pub fn compact(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let nfkc: String = text.nfkc().collect();
    nfkc.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn similar(observed: &str, expected: &str, threshold: f64) -> bool {
    let a: Vec<char> = compact(observed).chars().collect();
    let b: Vec<char> = compact(expected).chars().collect();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if (a.len() as f64) < 0.6 * (b.len() as f64) {
        return false;
    }
    let b_prefix: &[char] = if a.len() < b.len() {
        &b[..a.len()]
    } else {
        &b[..]
    };
    let r1 = sequence_matcher_ratio(&a, &b);
    let r2 = sequence_matcher_ratio(&a, b_prefix);
    r1.max(r2) >= threshold
}

fn sequence_matcher_ratio(a: &[char], b: &[char]) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    fn find_blocks(
        a: &[char],
        a_lo: usize,
        a_hi: usize,
        b: &[char],
        b_lo: usize,
        b_hi: usize,
    ) -> usize {
        let mut best_i = a_lo;
        let mut best_j = b_lo;
        let mut best_size = 0;
        for i in a_lo..a_hi {
            for j in b_lo..b_hi {
                let mut k = 0;
                while i + k < a_hi && j + k < b_hi && a[i + k] == b[j + k] {
                    k += 1;
                }
                if k > best_size {
                    best_i = i;
                    best_j = j;
                    best_size = k;
                }
            }
        }
        if best_size == 0 {
            return 0;
        }
        best_size
            + find_blocks(a, a_lo, best_i, b, b_lo, best_j)
            + find_blocks(a, best_i + best_size, a_hi, b, best_j + best_size, b_hi)
    }
    let matches = find_blocks(a, 0, a.len(), b, 0, b.len());
    2.0 * (matches as f64) / (total as f64)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProfileInput {
    pub category: String,
    pub wechat_id: Option<String>,
    pub nickname: String,
    pub remark: Option<String>,
    pub region: Option<String>,
    pub source: Option<String>,
    pub added_on: Option<String>,
    pub common_groups: Option<i64>,
    pub enterprise: Option<String>,
    pub real_name: Option<String>,
    pub tags: Vec<String>,
    pub friend_permission: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpsertOutcome {
    Created(String),
    Updated(String),
    NeedsReview {
        reason: String,
        candidates: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TestTempDir(PathBuf);
    impl TestTempDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "wechat-store-test-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct StoreFixture {
        _temp: TestTempDir,
        state: PathBuf,
        store: HistoryStore,
        c: String,
    }

    fn bub(text: &str, direction: &str, kind: &str) -> Bubble {
        Bubble {
            text: text.to_string(),
            digest: text.to_string(),
            direction: direction.to_string(),
            kind: Some(kind.to_string()),
            media_id: None,
            phash: None,
            filename: None,
            sender: None,
            transfer_pending: None,
            image_source: None,
            x: None,
            y: None,
            width: None,
            height: None,
            extra: serde_json::Map::new(),
        }
    }

    fn fr(bubbles: Vec<Bubble>) -> Value {
        json!({
            "bubbles": bubbles
        })
    }

    fn setup_fixture() -> StoreFixture {
        let temp = TestTempDir::new();
        let state = temp.path().join("state");
        let store = HistoryStore::open(&state).unwrap();
        let c = store
            .ensure_contact(
                "acct",
                &json!({"recipient": "客户", "kind": "private"}),
                true,
            )
            .unwrap();
        StoreFixture {
            _temp: temp,
            state,
            store,
            c,
        }
    }

    fn rows(f: &StoreFixture, col: &str) -> Vec<String> {
        let sql = format!(
            "SELECT {} FROM messages WHERE contact_id=? ORDER BY seq",
            col
        );
        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let mut stmt = guard.prepare(&sql).unwrap();
        let mapped = stmt.query_map([&f.c], |r| r.get::<_, String>(0)).unwrap();
        mapped.filter_map(Result::ok).collect()
    }

    fn texts(f: &StoreFixture) -> Vec<String> {
        rows(f, "text")
    }
    fn captures(f: &StoreFixture) -> Vec<String> {
        rows(f, "capture")
    }
    fn senders(f: &StoreFixture) -> Vec<String> {
        rows(f, "sender")
    }

    #[test]
    fn record_frame_is_atomic() {
        let f = setup_fixture();
        let frame = fr(vec![
            bub("first", "inbound_visual", "text"),
            bub("second", "inbound_visual", "text"),
        ]);
        f.store.connection().lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_second BEFORE INSERT ON messages WHEN NEW.text='second' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
        ).unwrap();
        assert!(
            f.store
                .record_frame(&f.c, &frame, None, None, false)
                .is_err()
        );
        assert_eq!(texts(&f), Vec::<String>::new());
        let cursors: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM contact_cursor", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cursors, 0);
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_second")
            .unwrap();
        assert_eq!(
            f.store
                .record_frame(&f.c, &frame, None, None, false)
                .unwrap()
                .len(),
            2
        );
        assert!(
            f.store
                .record_frame(&f.c, &frame, None, None, false)
                .unwrap()
                .is_empty()
        );
        assert_eq!(texts(&f), vec!["first", "second"]);
    }

    #[test]
    fn record_bot_reply_rolls_back_send_when_message_fails() {
        let f = setup_fixture();
        f.store.connection().lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_reply BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
        ).unwrap();
        assert!(
            f.store
                .record_bot_reply(
                    &f.c,
                    "atomic",
                    "reply",
                    "triggered",
                    &json!({}),
                    &[],
                    None,
                    None
                )
                .is_err()
        );
        assert!(f.store.send("atomic").unwrap().is_none());
        assert!(texts(&f).is_empty());
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_reply")
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "atomic",
                "reply",
                "triggered",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        assert_eq!(texts(&f), vec!["reply"]);
    }

    #[test]
    fn record_bot_reply_recovers_half_written() {
        let f = setup_fixture();
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO sends VALUES(?,?,?,?,?,0,?,?,?)",
                params![
                    "half",
                    f.c,
                    "triggered",
                    "original reply",
                    "{}",
                    "[]",
                    10,
                    10
                ],
            )
            .unwrap();
        let mid = f
            .store
            .record_bot_reply(
                &f.c,
                "half",
                "changed retry reply",
                "triggered",
                &json!({}),
                &[],
                Some(10),
                None,
            )
            .unwrap();
        assert_eq!(
            f.store
                .record_bot_reply(
                    &f.c,
                    "half",
                    "original reply",
                    "triggered",
                    &json!({}),
                    &[],
                    Some(10),
                    None
                )
                .unwrap(),
            mid
        );
        assert_eq!(texts(&f), vec!["original reply"]);
        let conn = f.store.connection();
        let conn = conn.lock().unwrap();
        let counts: (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM sends), (SELECT COUNT(*) FROM messages)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 1));
    }

    #[test]
    fn concurrent_writers_keep_unique_seq() {
        let f = setup_fixture();
        let other = HistoryStore::open(&f.state).unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let write = |store: &HistoryStore, prefix: &str| {
                let mut errors = Vec::new();
                for i in 0..50 {
                    barrier.wait();
                    if let Err(e) = store.import_message(
                        &f.c,
                        &bub(&format!("{prefix}-{i}"), "inbound_visual", "text"),
                        i,
                        prefix,
                    ) {
                        errors.push(e.to_string());
                    }
                }
                assert!(errors.is_empty(), "write failures: {errors:?}");
            };
            let first = &f.store;
            let second = &other;
            let a = scope.spawn(move || write(first, "a"));
            let b = scope.spawn(move || write(second, "b"));
            // Joining both workers also surfaces any write error.
            a.join().unwrap();
            b.join().unwrap();
        });
        let conn = f.store.connection();
        let conn = conn.lock().unwrap();
        let counts: (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COUNT(DISTINCT seq), MIN(seq), MAX(seq) FROM messages",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(counts, (100, 100, 1, 100));
        assert_eq!(
            conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }

    #[test]
    fn test_store_legacy_history_cursor_resets_without_duplicates() {
        let f = setup_fixture();
        let frame = fr(vec![
            bub("a", "inbound_visual", "text"),
            bub("b", "inbound_visual", "text"),
            bub("c", "inbound_visual", "text"),
        ]);
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO contact_cursor VALUES(?,?,?)",
                params![
                    f.c,
                    json!([["inbound_visual", "a"], ["inbound_visual", "b"]]).to_string(),
                    0
                ],
            )
            .unwrap();
        let res = f
            .store
            .record_frame(&f.c, &frame, None, None, false)
            .unwrap();
        assert_eq!(res.len(), 0);
        assert_eq!(texts(&f).len(), 0);
        let stored_str: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row("SELECT frame_fingerprints FROM contact_cursor", [], |r| {
                r.get(0)
            })
            .unwrap();
        let stored: Vec<Value> = serde_json::from_str(&stored_str).unwrap();
        assert_eq!(stored[0].as_array().unwrap().len(), 3);
    }

    #[test]
    fn test_store_same_size_older_image_is_not_matched_to_a_new_one() {
        let f = setup_fixture();
        let img = |h: &str| Bubble {
            text: "[图片]".to_string(),
            digest: "image:50:40".to_string(),
            direction: "inbound_visual".to_string(),
            kind: Some("image".to_string()),
            media_id: None,
            phash: Some(h.to_string()),
            filename: None,
            sender: None,
            transfer_pending: None,
            image_source: None,
            x: None,
            y: None,
            width: None,
            height: None,
            extra: serde_json::Map::new(),
        };
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("a", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let old = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a", "inbound_visual", "text"),
                    img("0000000000000000"),
                ]),
                None,
                None,
                false,
            )
            .unwrap()[0]["message_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            f.store
                .match_recent_inbound(&f.c, &[img("ffffffffffffffff")])
                .unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            f.store
                .match_recent_inbound(&f.c, &[img("000000000000000f")])
                .unwrap(),
            vec![old]
        );
    }

    #[test]
    fn test_store_reconciled_image_is_not_recorded_twice() {
        let f = setup_fixture();
        let img = |h: &str| Bubble {
            text: "[图片]".to_string(),
            digest: "image:50:40".to_string(),
            direction: "inbound_visual".to_string(),
            kind: Some("image".to_string()),
            media_id: Some(h.repeat(4)),
            phash: Some(h.to_string()),
            filename: None,
            sender: None,
            transfer_pending: None,
            image_source: None,
            x: None,
            y: None,
            width: None,
            height: None,
            extra: serde_json::Map::new(),
        };
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("a", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a", "inbound_visual", "text"),
                    img("0f0f0f0f0f0f0f0f"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a", "inbound_visual", "text"),
                    img("0f0f0f0f0f0f0f00"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(texts(&f), vec!["a", "[图片]"]);
    }

    #[test]
    fn test_store_migration_adds_understanding_columns() {
        let f = setup_fixture();
        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let mut stmt = guard.prepare("PRAGMA table_info(media)").unwrap();
        let cols: HashSet<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(cols.contains("understanding"));
        assert!(cols.contains("understood_at"));
    }

    #[test]
    fn test_store_recent_context_includes_media_understanding() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let img = Bubble {
            text: "[图片]".to_string(),
            digest: "image:1:1".to_string(),
            phash: Some("0".repeat(16)),
            direction: "inbound_visual".to_string(),
            kind: Some("image".to_string()),
            media_id: None,
            filename: None,
            sender: None,
            transfer_pending: None,
            image_source: None,
            x: None,
            y: None,
            width: None,
            height: None,
            extra: serde_json::Map::new(),
        };
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text"), img]),
                None,
                None,
                false,
            )
            .unwrap();
        let source = f._temp.path().join("a.png");
        fs::write(&source, b"\x89PNG\r\n\x1a\nx").unwrap();
        let mid = rows[0]["message_id"].as_str().unwrap();
        let media_id = f
            .store
            .attach_media(mid, &source, "image", None, "original", None)
            .unwrap();

        let context = f.store.recent_context(&f.c, 5, &HashSet::new()).unwrap();
        let last_media = &context.last().unwrap()["media"];
        assert!(last_media["understanding"].is_null());
        let media_path = last_media["path"].as_str().unwrap();
        assert!(Path::new(media_path).is_file());

        let long_text = "一张快递单".repeat(300);
        f.store.set_understanding(&media_id, &long_text).unwrap();
        let context2 = f.store.recent_context(&f.c, 5, &HashSet::new()).unwrap();
        let understanding = context2.last().unwrap()["media"]["understanding"]
            .as_str()
            .unwrap();
        assert_eq!(understanding.chars().count(), 1000);
        assert!(context2[0].get("media").is_none());
    }

    #[test]
    fn test_store_schema_created_private_and_wal() {
        let f = setup_fixture();
        let db = f.state.join("history").join("history.sqlite3");
        let meta = fs::metadata(&db).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let dir_meta = fs::metadata(f.state.join("history")).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);

        let journal_mode: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let mut stmt = guard.prepare("SELECT name FROM sqlite_master").unwrap();
        let tables: HashSet<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        for t in &[
            "contacts",
            "contact_names",
            "messages",
            "sends",
            "media",
            "media_jobs",
            "contact_cursor",
            "merges",
            "schema_migrations",
            "messages_fts",
        ] {
            assert!(tables.contains(*t), "missing table {}", t);
        }
    }

    #[test]
    fn test_store_reopen_keeps_data() {
        let f = setup_fixture();
        drop(f.store);
        let store2 = HistoryStore::open(&f.state).unwrap();
        assert_eq!(store2.resolve("acct", "客户").unwrap(), Some(f.c));
    }

    #[test]
    fn test_store_ensure_contact_is_stable_and_alias_aware() {
        let f = setup_fixture();
        let a = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "🍓小美", "kind": "private", "aliases": ["@小美"]}),
                true,
            )
            .unwrap();
        assert!(a.starts_with("c_") && a.len() == 18);
        assert_eq!(
            f.store
                .ensure_contact(
                    "acct",
                    &json!({"recipient": "🍓小美", "kind": "private"}),
                    true
                )
                .unwrap(),
            a
        );
        assert_eq!(f.store.resolve("acct", "小美").unwrap(), Some(a.clone()));
        assert_eq!(f.store.resolve("acct", "@小美").unwrap(), Some(a.clone()));
        assert_eq!(f.store.resolve("other-acct", "小美").unwrap(), None);
    }

    #[test]
    fn test_store_rename_keeps_contact_when_old_name_is_alias() {
        let f = setup_fixture();
        let a = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "旧名", "kind": "private"}),
                true,
            )
            .unwrap();
        assert_eq!(
            f.store
                .ensure_contact(
                    "acct",
                    &json!({"recipient": "新名", "kind": "private", "aliases": ["旧名"]}),
                    true
                )
                .unwrap(),
            a
        );
        assert_eq!(f.store.resolve("acct", "新名").unwrap(), Some(a.clone()));
        let display: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT display_name FROM contacts WHERE contact_id=?",
                [&a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(display, "新名");
    }

    #[test]
    fn test_store_merge_follows_and_unmerge_restores() {
        let f = setup_fixture();
        let a = f
            .store
            .ensure_contact("acct", &json!({"recipient": "甲", "kind": "private"}), true)
            .unwrap();
        let b = f
            .store
            .ensure_contact("acct", &json!({"recipient": "乙", "kind": "private"}), true)
            .unwrap();
        let mid = f.store.merge(&b, &a, "改名").unwrap();
        assert_eq!(f.store.resolve("acct", "乙").unwrap(), Some(a.clone()));
        assert_eq!(f.store.canonical(b.clone()).unwrap(), a);
        f.store.unmerge(mid).unwrap();
        assert_eq!(f.store.resolve("acct", "乙").unwrap(), Some(b));
    }

    #[test]
    fn test_store_conflicting_name_key_rejected() {
        let f = setup_fixture();
        f.store
            .ensure_contact(
                "acct",
                &json!({"recipient": "小美", "kind": "private"}),
                true,
            )
            .unwrap();
        f.store
            .ensure_contact(
                "acct",
                &json!({"recipient": "别人", "kind": "private"}),
                true,
            )
            .unwrap();
        let res = f.store.ensure_contact(
            "acct",
            &json!({"recipient": "别人", "kind": "private", "aliases": ["🍓小美"]}),
            true,
        );
        assert!(res.is_err());
    }

    #[test]
    fn test_store_observe_name_reports_known() {
        let f = setup_fixture();
        assert_eq!(f.store.observe_name(&f.c, "客户").unwrap(), true);
        assert_eq!(f.store.observe_name(&f.c, "客户✨新").unwrap(), false);
        let src: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT source FROM contact_names WHERE raw_name='客户✨新'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(src, "observed");
    }

    #[test]
    fn test_store_first_frame_is_baseline_then_live_increment() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a", "inbound_visual", "text"),
                    bub("b", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a", "inbound_visual", "text"),
                    bub("b", "outbound_visual", "text"),
                    bub("c", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["text"].as_str().unwrap(), "c");
        assert_eq!(rows[0]["capture"].as_str().unwrap(), "live");
        assert_eq!(rows[0]["sender"].as_str().unwrap(), "customer");
        assert_eq!(captures(&f), vec!["baseline", "baseline", "live"]);
        assert_eq!(senders(&f), vec!["customer", "self_other", "customer"]);
    }

    #[test]
    fn test_store_identical_repeats_are_two_messages() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("x", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("x", "inbound_visual", "text"),
                    bub("好", "inbound_visual", "text"),
                    bub("好", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(texts(&f), vec!["x", "好", "好"]);
    }

    #[test]
    fn test_store_replaying_same_frame_after_crash_writes_nothing() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("x", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let frame = fr(vec![
            bub("x", "inbound_visual", "text"),
            bub("y", "inbound_visual", "text"),
        ]);
        f.store
            .record_frame(&f.c, &frame, None, None, false)
            .unwrap();
        let empty = f
            .store
            .record_frame(&f.c, &frame, None, None, false)
            .unwrap();
        assert_eq!(empty.len(), 0);
        assert_eq!(texts(&f), vec!["x", "y"]);
    }

    #[test]
    fn test_store_ambiguous_and_gap_are_kept_and_marked() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("A", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        for _ in 0..2 {
            f.store
                .record_frame(
                    &f.c,
                    &fr(vec![
                        bub("A", "inbound_visual", "text"),
                        bub("A", "inbound_visual", "text"),
                    ]),
                    None,
                    None,
                    false,
                )
                .unwrap();
        }
        assert_eq!(captures(&f).last().unwrap(), "ambiguous");
        for _ in 0..2 {
            f.store
                .record_frame(
                    &f.c,
                    &fr(vec![bub("完全不同", "inbound_visual", "text")]),
                    None,
                    None,
                    false,
                )
                .unwrap();
        }
        assert_eq!(captures(&f).last().unwrap(), "rebaseline_gap");
        assert_eq!(texts(&f), vec!["A", "A", "完全不同"]);
    }

    #[test]
    fn test_store_single_jittery_gap_frame_writes_nothing() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("x", "inbound_visual", "text"),
                    bub("y", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let res = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("滚动中", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(res.len(), 0);
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("x", "inbound_visual", "text"),
                    bub("y", "inbound_visual", "text"),
                    bub("z", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(texts(&f), vec!["x", "y", "z"]);
        assert_eq!(captures(&f), vec!["baseline", "baseline", "live"]);
    }

    #[test]
    fn test_store_ambiguous_certain_tail_is_live() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("A", "inbound_visual", "text"),
                    bub("A", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        for _ in 0..2 {
            f.store
                .record_frame(
                    &f.c,
                    &fr(vec![
                        bub("A", "inbound_visual", "text"),
                        bub("A", "inbound_visual", "text"),
                        bub("next", "inbound_visual", "text"),
                    ]),
                    None,
                    None,
                    false,
                )
                .unwrap();
        }
        assert_eq!(captures(&f).last().unwrap(), "live");
        assert_eq!(texts(&f).last().unwrap(), "next");
    }

    #[test]
    fn test_store_bot_reply_echo_is_paired_not_duplicated() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "bot-service-k",
                "你好～",
                "attempting",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store
            .update_send("bot-service-k", "triggered", None)
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问", "inbound_visual", "text"),
                    bub("你好~", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f), vec!["customer", "bot"]);
        assert_eq!(
            f.store.send("bot-service-k").unwrap().unwrap()["echo_observed"]
                .as_bool()
                .unwrap(),
            true
        );
    }

    #[test]
    fn test_store_bot_reply_is_idempotent() {
        let f = setup_fixture();
        let a = f
            .store
            .record_bot_reply(&f.c, "k", "回复", "attempting", &json!({}), &[], None, None)
            .unwrap();
        assert_eq!(
            f.store
                .record_bot_reply(&f.c, "k", "回复", "attempting", &json!({}), &[], None, None)
                .unwrap(),
            a
        );
        assert_eq!(senders(&f), vec!["bot"]);
    }

    #[test]
    fn test_store_ocr_noisy_echo_still_pairs() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "k",
                "在的，我是AI客服助手。有什么可以帮您？我这边暂时没有订单信息。",
                "attempting",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store.update_send("k", "triggered", None).unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("在吗", "inbound_visual", "text"),
                    bub(
                        "在的，我是 Al客服助手。有什么可以帮您？我这边暂\n时没有订单信息",
                        "outbound_visual",
                        "text",
                    ),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f), vec!["customer", "bot"]);
        assert_eq!(
            f.store.send("k").unwrap().unwrap()["echo_observed"]
                .as_bool()
                .unwrap(),
            true
        );
    }

    #[test]
    fn test_store_different_outbound_after_bot_reply_is_self_other() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "k",
                "在的，我是AI客服助手。",
                "attempting",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store.update_send("k", "triggered", None).unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("在吗", "inbound_visual", "text"),
                    bub("人工：订单已经发顺丰了", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f), vec!["customer", "bot", "self_other"]);
    }

    #[test]
    fn claimed_bot_echo_seen_again_is_not_recorded() {
        let f = observed_reply_fixture("机器人回复", "机器人回复");
        let other = fr(vec![bub("不连续的画面", "inbound_visual", "text")]);
        for _ in 0..2 {
            f.store
                .record_frame(&f.c, &other, None, None, false)
                .unwrap();
        }
        let before = texts(&f);
        let echo = fr(vec![bub("机器人回复", "outbound_visual", "text")]);
        for _ in 0..2 {
            let rows = f
                .store
                .record_frame(&f.c, &echo, None, None, false)
                .unwrap();
            assert!(
                rows.is_empty(),
                "a claimed bot echo must not become self_other on rebaseline"
            );
        }
        assert_eq!(texts(&f), before);
        assert_eq!(senders(&f), ["bot", "customer"]);
        assert_claimed_echo_digest(&f, "机器人回复");
    }

    #[test]
    fn manual_duplicate_text_still_recorded() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问题", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问题", "inbound_visual", "text"),
                    bub("好的", "outbound_visual", "text"),
                    bub("好的", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f), ["customer", "self_other", "self_other"]);
        let digests: Vec<String> = f
            .store
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT bubble_digest FROM messages WHERE sender='self_other' ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(digests, ["好的", "好的"]);
    }

    #[test]
    fn claimed_echo_deduplication_only_uses_last_200_contact_messages() {
        for newer_count in [199, 200] {
            let f = observed_reply_fixture("机器人回复", "机器人回复");
            let mut bubbles = vec![bub("机器人回复", "outbound_visual", "text")];
            for i in 0..newer_count {
                bubbles.push(bub(&format!("问题{i}"), "inbound_visual", "text"));
            }
            f.store
                .record_frame(&f.c, &fr(bubbles.clone()), None, None, false)
                .unwrap();
            bubbles.push(bub("机器人回复", "outbound_visual", "text"));
            let rows = f
                .store
                .record_frame(&f.c, &fr(bubbles), None, None, false)
                .unwrap();
            assert_eq!(rows.len(), usize::from(newer_count == 200));
            if newer_count == 200 {
                assert_eq!(rows[0]["sender"], "self_other");
            }
        }
    }

    #[test]
    fn claimed_echo_deduplication_does_not_cross_contacts() {
        let f = observed_reply_fixture("机器人回复", "机器人回复");
        let other = f
            .store
            .ensure_contact(
                "fixture",
                &json!({"recipient": "另一个客户", "kind": "private"}),
                false,
            )
            .unwrap();
        let rows = f
            .store
            .record_frame(
                &other,
                &fr(vec![bub("机器人回复", "outbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["sender"], "self_other");
    }

    #[test]
    fn claimed_echo_does_not_claim_another_identical_bot_reply() {
        let f = observed_reply_fixture("机器人回复", "机器人回复");
        f.store
            .record_bot_reply(
                &f.c,
                "next-send",
                "机器人回复",
                "triggered",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM contact_cursor WHERE contact_id=?",
                params![f.c],
            )
            .unwrap();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("机器人回复", "outbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        assert!(rows.is_empty());
        let digest: Option<String> = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT bubble_digest FROM messages WHERE send_key='next-send'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(digest.is_none());
        assert_eq!(
            f.store.send("next-send").unwrap().unwrap()["echo_observed"],
            false
        );
        assert_eq!(senders(&f), ["bot", "bot"]);
    }

    fn assert_claimed_echo_digest(f: &StoreFixture, observed: &str) {
        let digest: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT bubble_digest FROM messages WHERE send_key='ocr-send'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(digest, observed);
    }

    fn observed_reply_fixture(sent: &str, observed: &str) -> StoreFixture {
        let f = setup_fixture();
        f.store
            .record_bot_reply(
                &f.c,
                "ocr-send",
                sent,
                "triggered",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub(observed, "outbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f
    }

    fn assert_claimed_echo(f: &StoreFixture, observed: &str) {
        assert_eq!(senders(f), vec!["bot"]);
        let digest: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT bubble_digest FROM messages WHERE sender='bot'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(digest, observed);
        assert_eq!(
            f.store.send("ocr-send").unwrap().unwrap()["echo_observed"],
            true
        );
    }

    #[test]
    fn echo_with_ocr_confusions_is_claimed_as_bot() {
        let observed =
            "◎示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写\n着海带、饮用水、食用盐";
        let f = observed_reply_fixture(
            "@示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写着海带、饮用水、食用盐",
            observed,
        );
        assert_claimed_echo(&f, observed);
    }

    #[test]
    fn echo_al_for_ai_is_claimed() {
        let observed = "收到，我是Al客服助手。本轮消息已正常接收";
        let f = observed_reply_fixture("收到，我是AI客服助手。本轮消息已正常接收", observed);
        assert_claimed_echo(&f, observed);
    }

    #[test]
    fn real_manual_reply_stays_self_other() {
        let f = observed_reply_fixture(
            "收到，我是AI客服助手。本轮消息已正常接收",
            "好的，我马上处理",
        );
        assert_eq!(senders(&f), vec!["bot", "self_other"]);
    }

    fn reply_turn_fixture() -> (StoreFixture, Vec<String>) {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("A", "inbound_visual", "text"),
                    bub("B", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let ids = f
            .store
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT message_id FROM messages ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<String>>>()
            .unwrap();
        (f, ids)
    }

    #[test]
    fn bot_reply_to_earlier_turn_does_not_cover_newer_message() {
        let (f, ids) = reply_turn_fixture();
        f.store
            .record_bot_reply(
                &f.c,
                "S1",
                "R_A",
                "triggered",
                &json!({}),
                &ids[..1],
                None,
                None,
            )
            .unwrap();
        assert!(!f.store.replied_after(&f.c, &ids[1..], Some("S2")).unwrap());
    }

    #[test]
    fn bot_reply_covering_message_counts() {
        let (f, ids) = reply_turn_fixture();
        f.store
            .record_bot_reply(
                &f.c,
                "S1",
                "R_AB",
                "triggered",
                &json!({}),
                &ids,
                None,
                None,
            )
            .unwrap();
        assert!(f.store.replied_after(&f.c, &ids[1..], Some("S2")).unwrap());
    }

    #[test]
    fn manual_outbound_after_message_counts() {
        let (f, ids) = reply_turn_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("A", "inbound_visual", "text"),
                    bub("B", "inbound_visual", "text"),
                    bub("manual reply", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert!(f.store.replied_after(&f.c, &ids[1..], Some("S2")).unwrap());
    }

    #[test]
    fn test_store_replied_after_sees_manual_reply() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("在吗", "inbound_visual", "text"),
                    bub("图片呢", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let ids: Vec<String> = f
            .store
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT message_id FROM messages WHERE text='图片呢'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), false);
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("在吗", "inbound_visual", "text"),
                    bub("图片呢", "inbound_visual", "text"),
                    bub("人工：收到", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), true);
        assert_eq!(f.store.replied_after(&f.c, &[], None).unwrap(), false);
    }

    #[test]
    fn test_store_replied_after_ignores_failed_bot_send() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("在吗", "inbound_visual", "text"),
                    bub("图片呢", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let ids: Vec<String> = f
            .store
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT message_id FROM messages WHERE text='图片呢'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        f.store
            .record_bot_reply(&f.c, "k", "在的", "generated", &json!({}), &ids, None, None)
            .unwrap();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), false);
        f.store.update_send("k", "triggered", None).unwrap();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), true);
    }

    #[test]
    fn test_store_replied_after_ignores_own_send_and_not_sent() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("在吗", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let ids: Vec<String> = f
            .store
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT message_id FROM messages WHERE text='在吗'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        f.store
            .record_bot_reply(&f.c, "k", "在的", "generated", &json!({}), &ids, None, None)
            .unwrap();
        f.store.update_send("k", "attempting", None).unwrap();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), true);
        assert_eq!(f.store.replied_after(&f.c, &ids, Some("k")).unwrap(), false);
        f.store.update_send("k", "not_sent", None).unwrap();
        assert_eq!(f.store.replied_after(&f.c, &ids, None).unwrap(), false);
    }

    #[test]
    fn test_store_old_or_imported_reply_is_not_echo_target() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "old",
                "好的，稍等",
                "triggered",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store
            .connection()
            .lock()
            .unwrap()
            .execute(
                "UPDATE sends SET created_at=created_at-11*60*1000 WHERE send_key=?",
                ["old"],
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "imp",
                "已发货",
                "triggered",
                &json!({}),
                &[],
                None,
                Some("imported"),
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问", "inbound_visual", "text"),
                    bub("好的，稍等", "outbound_visual", "text"),
                    bub("已发货", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(
            senders(&f),
            vec!["customer", "bot", "bot", "self_other", "self_other"]
        );
    }

    #[test]
    fn test_store_unpaired_outbound_is_self_other() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问", "inbound_visual", "text"),
                    bub("人工回复", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f).last().unwrap(), "self_other");
    }

    #[test]
    fn test_store_superseded_reply_is_not_echo_target() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(&f.c, "k", "好的", "generated", &json!({}), &[], None, None)
            .unwrap();
        f.store.update_send("k", "superseded", None).unwrap();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问", "inbound_visual", "text"),
                    bub("好的", "outbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(senders(&f), vec!["customer", "bot", "self_other"]);
    }

    #[test]
    fn test_store_recent_context_limit_order_and_exclusions() {
        let f = setup_fixture();
        let bubbles: Vec<Bubble> = (0..8)
            .map(|i| bub(&i.to_string(), "inbound_visual", "text"))
            .collect();
        f.store
            .record_frame(&f.c, &fr(bubbles), None, None, false)
            .unwrap();
        f.store
            .record_bot_reply(&f.c, "k1", "作废", "generated", &json!({}), &[], None, None)
            .unwrap();
        f.store.update_send("k1", "superseded", None).unwrap();
        let ctx = f.store.recent_context(&f.c, 5, &HashSet::new()).unwrap();
        let txts: Vec<&str> = ctx.iter().map(|x| x["text"].as_str().unwrap()).collect();
        assert_eq!(txts, vec!["3", "4", "5", "6", "7"]);
        assert!(ctx.iter().all(|x| x["role"].as_str().unwrap() == "user"));
    }

    #[test]
    fn test_store_recent_context_roles_exclude_ids_and_merged() {
        let f = setup_fixture();
        let other = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "旧号", "kind": "private"}),
                true,
            )
            .unwrap();
        f.store
            .record_frame(
                &other,
                &fr(vec![bub("旧问题", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store.merge(&other, &f.c, "").unwrap();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("问", "inbound_visual", "text"),
                    bub("答", "outbound_visual", "text"),
                    bub("新", "inbound_visual", "text"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let mut excluded = HashSet::new();
        excluded.insert(
            rows.last().unwrap()["message_id"]
                .as_str()
                .unwrap()
                .to_string(),
        );
        let ctx = f.store.recent_context(&f.c, 10, &excluded).unwrap();
        let roles_texts: Vec<(&str, &str)> = ctx
            .iter()
            .map(|x| (x["role"].as_str().unwrap(), x["text"].as_str().unwrap()))
            .collect();
        assert_eq!(
            roles_texts,
            vec![("user", "旧问题"), ("user", "问"), ("assistant", "答")]
        );
    }

    #[test]
    fn test_store_recent_context_excludes_never_attempted_reply() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("问", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "g",
                "未发出",
                "generated",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        f.store
            .record_bot_reply(
                &f.c,
                "u",
                "可能已发出",
                "unknown",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        let ctx = f.store.recent_context(&f.c, 5, &HashSet::new()).unwrap();
        let txts: Vec<&str> = ctx.iter().map(|x| x["text"].as_str().unwrap()).collect();
        assert_eq!(txts, vec!["问", "可能已发出"]);
    }

    #[test]
    fn test_store_contact_time_index_exists() {
        let f = setup_fixture();
        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let mut stmt = guard.prepare("PRAGMA index_list('messages')").unwrap();
        let names: HashSet<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(names.contains("messages_contact_time"));
    }

    #[test]
    fn test_store_fts_trigger_indexes_text() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("还是上次那个款", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let hit: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM messages_fts WHERE messages_fts match ?",
                ["\"上次那\""],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hit, 1);
    }

    #[test]
    fn test_store_attach_media_content_addressed_and_private() {
        let f = setup_fixture();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("[图片]", "inbound_visual", "image")]),
                None,
                None,
                false,
            )
            .unwrap();
        let row = &rows[0];
        let src = f._temp.path().join("x.png");
        fs::write(&src, b"png").unwrap();
        let mid = f
            .store
            .attach_media(
                row["message_id"].as_str().unwrap(),
                &src,
                "image",
                None,
                "chat_thumbnail",
                None,
            )
            .unwrap();
        let path = f
            .state
            .join("history")
            .join("media")
            .join(&mid[..2])
            .join(format!("{}.png", mid));
        assert_eq!(fs::read(&path).unwrap(), b"png");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let linked: String = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT media_id FROM messages WHERE message_id=?",
                [row["message_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, mid);
    }

    #[test]
    fn test_store_oversized_media_rejected() {
        let f = setup_fixture();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("big.pdf", "inbound_visual", "file")]),
                None,
                None,
                false,
            )
            .unwrap();
        let row = &rows[0];
        let src = f._temp.path().join("big.pdf");
        fs::write(&src, vec![b'0'; 10 * 1024 * 1024 + 1]).unwrap();
        let res = f.store.attach_media(
            row["message_id"].as_str().unwrap(),
            &src,
            "file",
            Some("big.pdf"),
            "original",
            Some(10 * 1024 * 1024),
        );
        assert!(res.is_err());
    }

    #[test]
    fn test_store_attach_media_follows_configurable_limit_and_names_it() {
        let f = setup_fixture();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("file.bin", "inbound_visual", "file")]),
                None,
                None,
                false,
            )
            .unwrap();
        let row = &rows[0];
        let message_id = row["message_id"].as_str().unwrap();

        let src = f._temp.path().join("file.bin");
        fs::write(&src, vec![b'x'; 200]).unwrap();

        let err100 = f
            .store
            .attach_media(
                message_id,
                &src,
                "file",
                Some("file.bin"),
                "original",
                Some(100),
            )
            .unwrap_err();
        assert!(
            err100.to_string().contains("media larger than 100 bytes"),
            "expected 'media larger than 100 bytes', got: {}",
            err100
        );

        let src_big = f._temp.path().join("big.bin");
        fs::write(&src_big, vec![b'0'; 50 * 1024 * 1024 + 1]).unwrap();
        let err50mb = f
            .store
            .attach_media(
                message_id,
                &src_big,
                "file",
                Some("big.bin"),
                "original",
                Some(50 * 1024 * 1024),
            )
            .unwrap_err();
        assert!(
            err50mb.to_string().contains("media larger than 50MB"),
            "expected 'media larger than 50MB', got: {}",
            err50mb
        );
    }

    #[test]
    fn test_store_file_messages_queue_download_with_backoff() {
        let f = setup_fixture();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("报价.pdf", "inbound_visual", "file")]),
                None,
                None,
                false,
            )
            .unwrap();
        let row = &rows[0];
        let job = f.store.next_media_job(&f.c).unwrap().unwrap();
        assert_eq!(
            job["message_id"].as_str().unwrap(),
            row["message_id"].as_str().unwrap()
        );
        f.store
            .finish_media_job(
                row["message_id"].as_str().unwrap(),
                "failed",
                Some("timeout"),
            )
            .unwrap();
        assert!(f.store.next_media_job(&f.c).unwrap().is_none());
        assert_eq!(f.store.has_pending_media().unwrap(), true);
    }

    #[test]
    fn test_store_image_messages_are_not_queued() {
        let f = setup_fixture();
        f.store
            .record_frame(
                &f.c,
                &fr(vec![bub("[图片]", "inbound_visual", "image")]),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(f.store.has_pending_media().unwrap(), false);
    }

    #[test]
    fn test_store_failed_three_times_is_terminal_and_gone_is_terminal() {
        let f = setup_fixture();
        let rows = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![bub("a.pdf", "inbound_visual", "file")]),
                None,
                None,
                false,
            )
            .unwrap();
        let row = &rows[0];
        for _ in 0..3 {
            f.store
                .finish_media_job(row["message_id"].as_str().unwrap(), "failed", Some("x"))
                .unwrap();
        }
        assert_eq!(f.store.has_pending_media().unwrap(), false);
        let rows2 = f
            .store
            .record_frame(
                &f.c,
                &fr(vec![
                    bub("a.pdf", "inbound_visual", "file"),
                    bub("b.pdf", "inbound_visual", "file"),
                ]),
                None,
                None,
                false,
            )
            .unwrap();
        let other = &rows2[0];
        f.store
            .finish_media_job(other["message_id"].as_str().unwrap(), "gone", None)
            .unwrap();
        assert_eq!(f.store.has_pending_media().unwrap(), false);
    }

    #[test]
    fn test_store_interoperability_python_rust() {
        // Python HistoryStore.recent_context captured on 2026-11-09:
        // [{"role":"user","text":"Python写入的消息"},
        //  {"role":"assistant","text":"Rust回复的消息"}].
        let temp = TestTempDir::new();
        let state = temp.path().join("state");
        let store = HistoryStore::open(&state).unwrap();
        let cid = store
            .ensure_contact(
                "acct",
                &json!({
                    "recipient": "测试互通", "kind": "private", "aliases": ["别名"]
                }),
                true,
            )
            .unwrap();
        store
            .record_frame(
                &cid,
                &fr(vec![bub("Python写入的消息", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        store
            .record_bot_reply(
                &cid,
                "send_key_1",
                "Rust回复的消息",
                "triggered",
                &json!({}),
                &[],
                None,
                None,
            )
            .unwrap();
        drop(store);

        // Use the legacy reader's actual joins, projection and descending order.
        // Opening a fresh connection also checks the persisted schema and fields.
        let conn = Connection::open(state.join("history/history.sqlite3")).unwrap();
        let resolved: String = conn
            .query_row(
                "SELECT contact_id FROM contact_names WHERE account_id='acct' AND raw_name='别名'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(resolved, cid);
        let mut stmt = conn.prepare(
            "SELECT m.message_id, m.sender, m.text, d.kind, d.filename, d.understanding, d.path FROM messages m \
             LEFT JOIN sends s ON s.send_key=m.send_key LEFT JOIN media d ON d.media_id=m.media_id \
             WHERE m.contact_id=?1 AND NOT (m.sender='bot' AND s.status IN ('superseded','stopped_before_send','skipped_by_rule','generated','preparing_media','generating','already_replied','not_sent')) \
             ORDER BY m.observed_at DESC, m.rowid DESC").unwrap();
        let mut rows: Vec<Value> = stmt.query_map([&cid], |r| {
            let sender: String = r.get(1)?;
            let text: String = r.get(2)?;
            assert!(r.get::<_, Option<String>>(3)?.is_none());
            Ok(json!({"role": if sender == "customer" {"user"} else {"assistant"}, "text": text}))
        }).unwrap().map(|row| row.unwrap()).collect();
        rows.reverse();
        assert_eq!(
            rows,
            vec![
                json!({"role":"user","text":"Python写入的消息"}),
                json!({"role":"assistant","text":"Rust回复的消息"})
            ]
        );
        let send: (String, String) = conn
            .query_row(
                "SELECT reply_text, status FROM sends WHERE send_key='send_key_1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(send, ("Rust回复的消息".into(), "triggered".into()));
    }

    #[test]
    fn test_profile_migration_creates_table_and_addressbook_source() {
        let f = setup_fixture();
        let conn = f.store.connection();
        let guard = conn.lock().unwrap();

        // 1. 验证 contact_profiles 表存在
        let exists: bool = guard
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='contact_profiles'",
                [],
                |_| Ok(true),
            )
            .optional()
            .unwrap()
            .unwrap_or(false);
        assert!(exists, "contact_profiles table must exist after migration");

        // 2. 验证 contact_names 可插入 source='addressbook'
        let initial_count: i64 = guard
            .query_row("SELECT COUNT(*) FROM contact_names", [], |r| r.get(0))
            .unwrap();
        guard
            .execute(
                "INSERT INTO contact_names(contact_id, account_id, raw_name, name_key, source, first_seen_at, last_seen_at) VALUES(?,?,?,?,?,?,?)",
                params![&f.c, "acct", "通讯录好友", "通讯录好友", "addressbook", 1000, 1000],
            )
            .expect("should allow inserting source='addressbook'");
        let count_after: i64 = guard
            .query_row("SELECT COUNT(*) FROM contact_names", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count_after, initial_count + 1);
    }

    #[test]
    fn test_upsert_new_personal_creates_contact_and_names() {
        let f = setup_fixture();
        let input = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_t1".to_string()),
            nickname: "测试甲".to_string(),
            remark: Some("甲备注".to_string()),
            region: Some("北京 海淀".to_string()),
            source: Some("通过搜索添加".to_string()),
            added_on: Some("2024-01-01".to_string()),
            common_groups: Some(2),
            enterprise: None,
            real_name: None,
            tags: vec!["朋友".to_string()],
            friend_permission: Some("聊天、朋友圈".to_string()),
        };
        let outcome = f.store.upsert_profile("acct", &input, 1000).unwrap();
        match outcome {
            UpsertOutcome::Created(cid) => {
                assert_eq!(
                    f.store.resolve("acct", "甲备注").unwrap(),
                    Some(cid.clone())
                );
                assert_eq!(f.store.resolve("acct", "测试甲").unwrap(), Some(cid));
            }
            other => panic!("expected Created, got {:?}", other),
        }
    }

    #[test]
    fn test_upsert_same_wechat_id_updates_and_keeps_contact() {
        let f = setup_fixture();
        let input1 = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_t1".to_string()),
            nickname: "测试甲".to_string(),
            remark: Some("甲备注".to_string()),
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let cid = match f.store.upsert_profile("acct", &input1, 1000).unwrap() {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("expected Created, got {:?}", other),
        };

        let input2 = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_t1".to_string()),
            nickname: "测试甲".to_string(),
            remark: Some("新甲备注".to_string()),
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let entry = json!({"recipient":"甲备注","kind":"private"});
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), cid);
        let outcome2 = f.store.upsert_profile("acct", &input2, 2000).unwrap();
        assert_eq!(outcome2, UpsertOutcome::Updated(cid.clone()));
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), cid);
        assert_eq!(
            f.store
                .chat_titles("acct", &cid, vec!["甲备注".into()])
                .unwrap(),
            Some(vec!["新甲备注".into()])
        );
        assert_eq!(
            f.store.resolve("acct", "新甲备注").unwrap(),
            Some(cid.clone())
        );
        let mut other = input2;
        other.wechat_id = Some("entirely_different_id".into());
        other.nickname = "另一人".into();
        f.store.upsert_profile("acct", &other, 3000).unwrap();
        assert_eq!(
            f.store
                .chat_titles("acct", &cid, vec!["甲备注".into()])
                .unwrap(),
            None
        );
    }

    #[test]
    fn test_upsert_matches_existing_history_contact_by_unique_name() {
        let f = setup_fixture();
        // 已有聊过天的联系人"测试乙"（无资料）
        let orig_cid = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "测试乙", "kind": "private"}),
                true,
            )
            .unwrap();
        f.store
            .record_frame(
                &orig_cid,
                &fr(vec![bub("你好测试乙", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();
        let msg_count_before: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE contact_id=?",
                [&orig_cid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msg_count_before, 1);

        let input = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_t2".to_string()),
            nickname: "测试乙".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let outcome = f.store.upsert_profile("acct", &input, 3000).unwrap();
        assert_eq!(outcome, UpsertOutcome::Updated(orig_cid.clone()));

        let msg_count_after: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE contact_id=?",
                [&orig_cid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msg_count_after, 1, "messages count must remain unchanged");
    }

    #[test]
    fn test_upsert_ambiguous_name_needs_review() {
        let f = setup_fixture();
        // 创建两个不同联系人，都叫"重名丙"
        let c1 = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "c1_display", "kind": "private"}),
                true,
            )
            .unwrap();
        let c2 = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "c2_display", "kind": "private"}),
                true,
            )
            .unwrap();
        f.store.observe_name(&c1, "重名丙").unwrap();
        f.store.observe_name(&c2, "重名丙").unwrap();

        let input = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_bing".to_string()),
            nickname: "重名丙".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let outcome = f.store.upsert_profile("acct", &input, 4000).unwrap();
        match outcome {
            UpsertOutcome::NeedsReview {
                reason,
                mut candidates,
            } => {
                assert!(
                    reason.contains("ambiguous")
                        || reason.contains("conflict")
                        || !reason.is_empty()
                );
                candidates.sort();
                let mut expected = vec![c1, c2];
                expected.sort();
                assert_eq!(candidates, expected);
            }
            other => panic!("expected NeedsReview, got {:?}", other),
        }

        let reviews = f.store.pending_reviews("acct").unwrap();
        assert!(
            !reviews.is_empty(),
            "pending_reviews must list ambiguous profile review"
        );
    }

    #[test]
    fn test_upsert_wechat_id_conflict_needs_review() {
        let f = setup_fixture();
        // 先建立一个已有微信号 wxid_a 的联系人，名字为冲突丁
        let input_a = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_a".to_string()),
            nickname: "冲突丁".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let outcome_a = f.store.upsert_profile("acct", &input_a, 1000).unwrap();
        let cid_a = match outcome_a {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("expected Created, got {:?}", other),
        };

        // 再来同名但是微信号不同的 wxid_b
        let input_b = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_b".to_string()),
            nickname: "冲突丁".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let outcome_b = f.store.upsert_profile("acct", &input_b, 2000).unwrap();
        match outcome_b {
            UpsertOutcome::NeedsReview { reason, candidates } => {
                assert!(
                    reason.contains("wechat_id")
                        || reason.contains("conflict")
                        || !reason.is_empty()
                );
                assert!(candidates.contains(&cid_a));
            }
            other => panic!("expected NeedsReview, got {:?}", other),
        }

        // 验证原微信号未被覆盖
        let profiles = f.store.list_profiles("acct", None).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0]["wechat_id"].as_str().unwrap(), "wxid_a");
    }

    fn personal(wxid: &str, nick: &str) -> ProfileInput {
        ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some(wxid.to_string()),
            nickname: nick.to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        }
    }

    /// 两个不同的客户恰好同名、微信号明显不同：微信号是强身份，两个人都要建档，不能卡在待确认里。
    #[test]
    fn test_same_name_distinct_wechat_ids_are_two_people() {
        let f = setup_fixture();
        let a = f
            .store
            .upsert_profile("acct", &personal("wxid_alpha001", "同名戊"), 1000)
            .unwrap();
        assert!(matches!(a, UpsertOutcome::Created(_)), "{a:?}");
        let b = f
            .store
            .upsert_profile("acct", &personal("wxid_zeta9999", "同名戊"), 2000)
            .unwrap();
        assert!(
            matches!(b, UpsertOutcome::Created(_)),
            "明显不同的微信号应当是另一个人: {b:?}"
        );
        assert_eq!(f.store.list_profiles("acct", None).unwrap().len(), 2);
        assert!(f.store.pending_reviews("acct").unwrap().is_empty());
    }

    /// 同一待确认情况重复同步，不重复记录。
    #[test]
    fn test_repeated_review_is_not_duplicated() {
        let f = setup_fixture();
        f.store
            .upsert_profile("acct", &personal("wxid_t1abc", "复读己"), 1000)
            .unwrap();
        for t in [2000, 3000, 4000] {
            let r = f
                .store
                .upsert_profile("acct", &personal("wxid_t1abd", "复读己"), t)
                .unwrap();
            assert!(matches!(r, UpsertOutcome::NeedsReview { .. }), "{r:?}");
        }
        assert_eq!(f.store.pending_reviews("acct").unwrap().len(), 1);
    }

    /// 实机 2026-11-08（资料卡指纹）：企业微信里两个同名、不同企业的人，第二个按名字被并进第一个人的记录，
    /// 企业被覆盖（14 人只存下 12 个）。没有微信号时，按名字只能认"还没有通讯录资料"的联系人（如聊天里出现过的人）。
    #[test]
    fn test_weak_same_name_different_enterprise_are_two_people() {
        let f = setup_fixture();
        let mk = |ent: &str| ProfileInput {
            category: "work".to_string(),
            wechat_id: None,
            nickname: "同名员工".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: Some(ent.to_string()),
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let a = match f.store.upsert_profile("acct", &mk("甲企业"), 1000).unwrap() {
            UpsertOutcome::Created(c) => c,
            o => panic!("{o:?}"),
        };
        let b = match f.store.upsert_profile("acct", &mk("乙企业"), 1000).unwrap() {
            UpsertOutcome::Created(c) => c,
            o => panic!("同名不同企业必须新建，实际 {o:?}"),
        };
        assert_ne!(a, b);
        // 再同步一遍：各自更新，不互相覆盖
        assert!(
            matches!(f.store.upsert_profile("acct", &mk("甲企业"), 2000).unwrap(), UpsertOutcome::Updated(ref c) if *c == a)
        );
        assert!(
            matches!(f.store.upsert_profile("acct", &mk("乙企业"), 2000).unwrap(), UpsertOutcome::Updated(ref c) if *c == b)
        );
        let profiles = f.store.list_profiles("acct", Some("work")).unwrap();
        assert_eq!(profiles.len(), 2);
    }

    /// 实机 2026-11-08：同一个人两次同步识别出的企业名只差末尾一个标点，被当成另一个人新建、旧记录标成已删除。
    /// 企业名比较忽略标点和空格；有多条同名记录时优先认没被标记删除的。
    #[test]
    fn test_weak_match_ignores_enterprise_punctuation() {
        let f = setup_fixture();
        let mk = |ent: &str| ProfileInput {
            category: "work".to_string(),
            wechat_id: None,
            nickname: "员工己".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: Some(ent.to_string()),
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let a = match f
            .store
            .upsert_profile("acct", &mk("某某科技有限公司"), 1000)
            .unwrap()
        {
            UpsertOutcome::Created(c) => c,
            o => panic!("{o:?}"),
        };
        for ent in [
            "某某科技有限公司。",
            "某某科技 有限公司",
            "某某科技有限公司…",
        ] {
            assert!(
                matches!(f.store.upsert_profile("acct", &mk(ent), 2000).unwrap(), UpsertOutcome::Updated(ref c) if *c == a),
                "{ent}"
            );
        }
        assert_eq!(
            f.store.list_profiles("acct", Some("work")).unwrap().len(),
            1
        );
    }

    /// 实机 2026-11-08：允许名单里的私聊（聊天联系人）同步到带微信号的通讯录资料后没接上，列表里多出一条、
    /// 原会话显示没有微信号。资料卡昵称末尾多一个空格（名字后的图标被识别成空格）。
    #[test]
    fn test_strong_profile_attaches_to_allowlisted_chat_contact() {
        let f = setup_fixture();
        let chat = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "示例客户甲", "kind": "private"}),
                false,
            )
            .unwrap();
        let p = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_example_a".to_string()),
            nickname: "示例客户甲".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let out = f.store.upsert_profile("acct", &p, 1000).unwrap();
        assert!(
            matches!(out, UpsertOutcome::Updated(ref c) if *c == chat),
            "{out:?}"
        );
    }

    /// 实机 2026-11-08：允许名单联系人接上通讯录资料后，同名的通讯录名字把"允许名单"来源覆盖掉；核心重启时
    /// 按允许名单找不到它，又新建一条空联系人（列表里每人两条）。名字来源只能升级不能降级。
    #[test]
    fn test_addressbook_name_does_not_replace_config_source() {
        let f = setup_fixture();
        let entry = json!({"recipient": "示例客户乙", "kind": "private"});
        let chat = f.store.ensure_contact("acct", &entry, false).unwrap();
        let p = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_example_b".to_string()),
            nickname: "示例客户乙".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        assert!(
            matches!(f.store.upsert_profile("acct", &p, 1000).unwrap(), UpsertOutcome::Updated(ref c) if *c == chat)
        );
        // 核心重启后再按允许名单找：必须还是同一个联系人
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), chat);
        // 再同步一次也一样
        assert!(
            matches!(f.store.upsert_profile("acct", &p, 2000).unwrap(), UpsertOutcome::Updated(ref c) if *c == chat)
        );
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), chat);
    }

    #[test]
    fn test_profile_does_not_attach_to_same_name_group() {
        let f = setup_fixture();
        let group = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient":"分类测试","kind":"group"}),
                false,
            )
            .unwrap();
        let p = ProfileInput {
            category: "personal".into(),
            wechat_id: Some("wxid_kind".into()),
            nickname: "分类测试".into(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let cid = match f.store.upsert_profile("acct", &p, 1).unwrap() {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("{other:?}"),
        };
        assert_ne!(cid, group);
    }

    #[test]
    fn test_allowlisting_addressbook_contact_reuses_identity_and_kind() {
        let f = setup_fixture();
        let p = ProfileInput {
            category: "personal".into(),
            wechat_id: Some("wxid_fixture".into()),
            nickname: "同名测试".into(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let cid = match f.store.upsert_profile("acct", &p, 1000).unwrap() {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("{other:?}"),
        };
        let entry = json!({"recipient": p.nickname, "kind": "private"});
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), cid);
        assert_eq!(f.store.ensure_contact("acct", &entry, false).unwrap(), cid);
        let group = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": p.nickname, "kind": "group"}),
                false,
            )
            .unwrap();
        assert_ne!(group, cid);
        assert_ne!(f.store.ensure_contact("other", &entry, false).unwrap(), cid);
    }

    #[test]
    fn test_allowlisting_ambiguous_addressbook_name_does_not_create_contact() {
        let f = setup_fixture();
        for ent in ["企业甲", "企业乙"] {
            f.store
                .upsert_profile(
                    "acct",
                    &ProfileInput {
                        category: "work".into(),
                        wechat_id: None,
                        nickname: "重名测试".into(),
                        remark: None,
                        region: None,
                        source: None,
                        added_on: None,
                        common_groups: None,
                        enterprise: Some(ent.into()),
                        real_name: None,
                        tags: vec![],
                        friend_permission: None,
                    },
                    1000,
                )
                .unwrap();
        }
        assert!(
            f.store
                .ensure_contact(
                    "acct",
                    &json!({"recipient":"重名测试","kind":"private"}),
                    false
                )
                .is_err()
        );
        assert_eq!(f.store.list_profiles("acct", None).unwrap().len(), 2);
    }

    #[test]
    fn test_profile_name_failure_rolls_back_contact_and_profile() {
        let f = setup_fixture();
        f.store.connection().lock().unwrap().execute_batch(
            "CREATE TRIGGER fail_name BEFORE INSERT ON contact_names BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
        ).unwrap();
        let p = ProfileInput {
            category: "personal".into(),
            wechat_id: Some("wxid_atomic".into()),
            nickname: "事务测试".into(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        assert!(f.store.upsert_profile("atomic", &p, 1000).is_err());
        let count: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM contacts WHERE account_id='atomic'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        assert!(f.store.list_profiles("atomic", None).unwrap().is_empty());
    }

    /// 聊天里出现过的人（还没有通讯录资料）仍按名字接上通讯录资料
    #[test]
    fn test_weak_profile_attaches_to_chat_contact_without_profile() {
        let f = setup_fixture();
        let chat = f
            .store
            .ensure_contact(
                "acct",
                &json!({"recipient": "聊过的员工", "kind": "private"}),
                false,
            )
            .unwrap();
        let p = ProfileInput {
            category: "work".to_string(),
            wechat_id: None,
            nickname: "聊过的员工".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: Some("甲企业".to_string()),
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        assert!(
            matches!(f.store.upsert_profile("acct", &p, 1000).unwrap(), UpsertOutcome::Updated(ref c) if *c == chat)
        );
    }

    #[test]
    fn test_weak_identity_for_work_contact() {
        let f = setup_fixture();
        let input1 = ProfileInput {
            category: "work".to_string(),
            wechat_id: None,
            nickname: "企微员工戊".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: Some("某某企业".to_string()),
            real_name: Some("员工戊".to_string()),
            tags: vec![],
            friend_permission: None,
        };
        let outcome1 = f.store.upsert_profile("acct", &input1, 1000).unwrap();
        let cid = match outcome1 {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("expected Created, got {:?}", other),
        };

        let profiles = f.store.list_profiles("acct", Some("work")).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0]["identity"].as_str().unwrap(), "weak");

        // 再次同步同名同企业
        let input2 = ProfileInput {
            category: "work".to_string(),
            wechat_id: None,
            nickname: "企微员工戊".to_string(),
            remark: Some("备注戊".to_string()),
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: Some("某某企业".to_string()),
            real_name: Some("员工戊".to_string()),
            tags: vec!["客户组".to_string()],
            friend_permission: None,
        };
        let outcome2 = f.store.upsert_profile("acct", &input2, 2000).unwrap();
        assert_eq!(outcome2, UpsertOutcome::Updated(cid));
    }

    #[test]
    fn test_official_category_recorded() {
        let f = setup_fixture();
        let input = ProfileInput {
            category: "official".to_string(),
            wechat_id: Some("gh_test_official".to_string()),
            nickname: "测试公众号".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        f.store.upsert_profile("acct", &input, 1000).unwrap();
        let officials = f.store.list_profiles("acct", Some("official")).unwrap();
        assert_eq!(officials.len(), 1);
        assert_eq!(officials[0]["category"].as_str().unwrap(), "official");
        assert_eq!(
            officials[0]["wechat_id"].as_str().unwrap(),
            "gh_test_official"
        );
    }

    #[test]
    fn test_mark_missing_sets_removed_at_not_deleting() {
        let f = setup_fixture();
        let p1 = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_p1".to_string()),
            nickname: "联系人一".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let p2 = ProfileInput {
            category: "personal".to_string(),
            wechat_id: Some("wxid_p2".to_string()),
            nickname: "联系人二".to_string(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
        };
        let cid1 = match f.store.upsert_profile("acct", &p1, 1000).unwrap() {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("expected Created, got {:?}", other),
        };
        let cid2 = match f.store.upsert_profile("acct", &p2, 1000).unwrap() {
            UpsertOutcome::Created(cid) => cid,
            other => panic!("expected Created, got {:?}", other),
        };

        // 记录 p1 聊天消息
        f.store
            .record_frame(
                &cid1,
                &fr(vec![bub("你好p1", "inbound_visual", "text")]),
                None,
                None,
                false,
            )
            .unwrap();

        // mark_missing: 只有 cid1 出现，cid2 缺失
        let missing_count = f
            .store
            .mark_missing("acct", "personal", &[cid1.clone()], 2000)
            .unwrap();
        assert_eq!(missing_count, 1);

        // 验证 cid2 设置了 removed_at，但聊天记录和联系人未删除
        let profiles = f.store.list_profiles("acct", Some("personal")).unwrap();
        let prof1 = profiles.iter().find(|p| p["contact_id"] == cid1).unwrap();
        let prof2 = profiles.iter().find(|p| p["contact_id"] == cid2).unwrap();
        assert!(prof1["removed_at"].is_null());
        assert_eq!(prof2["removed_at"].as_i64().unwrap(), 2000);

        let msg_count: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE contact_id=?",
                [&cid1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msg_count, 1);

        // 再次出现时清空 removed_at
        let outcome2 = f.store.upsert_profile("acct", &p2, 3000).unwrap();
        assert_eq!(outcome2, UpsertOutcome::Updated(cid2.clone()));
        let profiles_after = f.store.list_profiles("acct", Some("personal")).unwrap();
        let prof2_after = profiles_after
            .iter()
            .find(|p| p["contact_id"] == cid2)
            .unwrap();
        assert!(prof2_after["removed_at"].is_null());
    }

    #[test]
    fn test_legacy_version_five_without_brain_table_is_upgraded() {
        let f = setup_fixture();
        {
            let conn = f.store.conn.lock().unwrap();
            conn.execute_batch(
                "DROP TABLE brain_turns; DELETE FROM schema_migrations WHERE version > 5;",
            )
            .unwrap();
        }
        f.store.migrate().unwrap();
        f.store.migrate().unwrap();
        let conn = f.store.conn.lock().unwrap();
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='brain_turns')", [], |r| r.get(0)
        ).unwrap();
        assert!(exists, "legacy version 5 must gain role snapshot storage");
    }

    #[test]
    fn test_brain_turns_provenance_lifecycle() {
        let f = setup_fixture();
        f.store.migrate().unwrap();

        let cid = f
            .store
            .ensure_contact(
                "acct_a",
                &json!({"recipient":"张三","kind":"private"}),
                false,
            )
            .unwrap();
        let snap = json!({"schema_version": 1, "assembly_sha256": "sha_111", "compiled": "你好"});
        let input_ids = vec!["m_1".to_string(), "m_2".to_string()];
        let obs = json!({"bubbles_count": 2});

        // 1. 记录快照
        f.store
            .record_brain_turn_snapshot(
                "acct_a", "turn_101", &cid, "snap_111", &snap, &input_ids, &obs,
            )
            .unwrap();

        // 2. 重复记录相同 snapshot_id 保持幂等
        assert!(
            f.store
                .record_brain_turn_snapshot(
                    "acct_a", "turn_101", &cid, "snap_111", &snap, &input_ids, &obs,
                )
                .is_ok()
        );

        // 3. 重复记录不同 snapshot_id 报 integrity_mismatch
        let err = f
            .store
            .record_brain_turn_snapshot(
                "acct_a", "turn_101", &cid, "snap_222", &snap, &input_ids, &obs,
            )
            .unwrap_err();
        assert!(err.to_string().contains("integrity_mismatch"));

        // 4. 更新决策
        let dec = json!({"action": "send", "reply": "你好！"});
        let model = json!({"provider": "test", "seconds": 1.2});
        f.store
            .update_brain_turn_decision("acct_a", "turn_101", &dec, &model, Some("send_k1"))
            .unwrap();

        // 5. 更新执行状态
        let exec = json!({"phase": "triggered", "delivery": "unknown"});
        f.store
            .update_brain_turn_execution("acct_a", "turn_101", &exec)
            .unwrap();

        // 6. 获取详情并验证各字段
        let detail = f
            .store
            .get_brain_turn_detail("acct_a", "turn_101")
            .unwrap()
            .expect("turn exists");
        assert_eq!(detail["turn_id"], "turn_101");
        assert_eq!(detail["contact_id"], cid);
        assert_eq!(detail["snapshot_id"], "snap_111");
        assert_eq!(detail["snapshot"]["assembly_sha256"], "sha_111");
        assert_eq!(detail["input_message_ids"], json!(["m_1", "m_2"]));
        assert_eq!(detail["decision"]["action"], "send");
        assert_eq!(detail["model"]["provider"], "test");
        assert_eq!(detail["send_key"], "send_k1");
        assert_eq!(detail["execution"]["phase"], "triggered");
        assert_eq!(detail["execution"]["delivery"], "unknown");

        // 7. 跨账号查询返回 None
        assert!(
            f.store
                .get_brain_turn_detail("acct_b", "turn_101")
                .unwrap()
                .is_none()
        );
    }

    // Pending replies ----------------------------------------------------------

    #[test]
    fn test_store_enqueue_pending_dedupes_same_open_bubble() {
        let f = setup_fixture();
        let bubble = bub("在吗", "inbound_visual", "text");

        let first = f
            .store
            .enqueue_pending(&f.c, "acct", std::slice::from_ref(&bubble), 1000)
            .unwrap();
        assert_eq!(first.len(), 1);
        assert!(first[0].starts_with("p_"));

        // 同一帧被重复处理：唯一索引 pending_open_once 吞掉第二条。
        let again = f
            .store
            .enqueue_pending(&f.c, "acct", std::slice::from_ref(&bubble), 2000)
            .unwrap();
        assert!(again.is_empty());

        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let (count, first_seen_at, attempts, status): (i64, i64, i64, String) = guard
            .query_row(
                "SELECT COUNT(*), MIN(first_seen_at), MIN(attempts), MIN(status)
                   FROM pending_replies WHERE contact_id=?",
                [&f.c],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (count, first_seen_at, attempts, status.as_str()),
            (1, 1000, 0, "pending")
        );
    }

    #[test]
    fn test_store_pending_enqueue_resolve_and_summary() {
        let f = setup_fixture();
        let a = bub("第一条", "inbound_visual", "text");
        let b = bub("第二条", "inbound_visual", "text");
        assert_eq!(
            f.store
                .enqueue_pending(&f.c, "acct", &[a], 1000)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            f.store
                .enqueue_pending(&f.c, "acct", &[b], 2000)
                .unwrap()
                .len(),
            1
        );

        // 两条不同气泡两行；按 first_seen_at 升序返回，bubbles 可解析回 Bubble。
        let open = f.store.open_pending(&f.c, 10).unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0]["bubbles"][0]["text"], "第一条");
        assert_eq!(open[0]["bubbles"][0]["digest"], "第一条");
        assert_eq!(open[1]["bubbles"][0]["text"], "第二条");
        assert_eq!(open[0]["first_seen_at"], 1000);
        assert_eq!(open[0]["attempts"], 0);
        assert_eq!(open[0]["status"], "pending");
        assert!(open[0]["last_error"].is_null());

        // 全库与单 contact 汇总一致；未出现的终态键补 0。
        let all = f.store.pending_summary(None).unwrap();
        let scoped = f.store.pending_summary(Some(&f.c)).unwrap();
        assert_eq!(all["open"], 2);
        assert_eq!(scoped["open"], 2);
        assert_eq!(all["oldest_ms"], 1000);
        assert_eq!(scoped["oldest_ms"], 1000);
        for status in [
            "pending",
            "replied",
            "failed_explicit",
            "handoff",
            "unresolved",
        ] {
            let expected: i64 = if status == "pending" { 2 } else { 0 };
            assert_eq!(scoped["by_status"][status], expected, "status {status}");
        }

        // 只结算最老的一条：open/oldest 跟着变，该行不再从 open_pending 返回。
        assert_eq!(
            f.store
                .resolve_pending(&f.c, &["第一条".to_string()], "replied", None)
                .unwrap(),
            1
        );
        let open = f.store.open_pending(&f.c, 10).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["bubbles"][0]["text"], "第二条");
        let summary = f.store.pending_summary(Some(&f.c)).unwrap();
        assert_eq!(summary["open"], 1);
        assert_eq!(summary["oldest_ms"], 2000);
        assert_eq!(summary["by_status"]["pending"], 1);
        assert_eq!(summary["by_status"]["replied"], 1);
        assert_eq!(summary["by_status"]["failed_explicit"], 0);
        assert_eq!(summary["by_status"]["handoff"], 0);
        assert_eq!(summary["by_status"]["unresolved"], 0);

        // 最后一条转人工后队列清空：oldest 是 null，终态计数保留。
        assert_eq!(
            f.store
                .resolve_pending(&f.c, &["第二条".to_string()], "handoff", Some("转人工"))
                .unwrap(),
            1
        );
        assert!(f.store.open_pending(&f.c, 10).unwrap().is_empty());
        assert!(f.store.open_pending(&f.c, 0).unwrap().is_empty());
        let summary = f.store.pending_summary(Some(&f.c)).unwrap();
        assert_eq!(summary["open"], 0);
        assert!(summary["oldest_ms"].is_null());
        assert_eq!(summary["by_status"]["pending"], 0);
        assert_eq!(summary["by_status"]["replied"], 1);
        assert_eq!(summary["by_status"]["handoff"], 1);
        assert_eq!(summary["by_status"]["unresolved"], 0);
    }

    #[test]
    fn test_store_resolve_pending_is_idempotent_and_rejects_bad_status() {
        let f = setup_fixture();
        let bubble = bub("重复结算", "inbound_visual", "text");
        f.store
            .enqueue_pending(&f.c, "acct", &[bubble], 1000)
            .unwrap();
        let digest = vec!["重复结算".to_string()];

        // "pending" 不是终态，未知状态同样拒绝，且都不触碰行。
        assert!(
            f.store
                .resolve_pending(&f.c, &digest, "pending", None)
                .is_err()
        );
        assert!(
            f.store
                .resolve_pending(&f.c, &digest, "done", None)
                .is_err()
        );
        assert_eq!(f.store.open_pending(&f.c, 10).unwrap().len(), 1);

        assert_eq!(
            f.store
                .resolve_pending(&f.c, &digest, "failed_explicit", Some("超时"))
                .unwrap(),
            1
        );
        // 已终态的行不会被第二次结算改写。
        assert_eq!(
            f.store
                .resolve_pending(&f.c, &digest, "replied", None)
                .unwrap(),
            0
        );

        let conn = f.store.connection();
        let guard = conn.lock().unwrap();
        let (status, attempts, last_error): (String, i64, Option<String>) = guard
            .query_row(
                "SELECT status, attempts, last_error FROM pending_replies WHERE contact_id=?",
                [&f.c],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (status.as_str(), attempts, last_error.as_deref()),
            ("failed_explicit", 1, Some("超时"))
        );
    }

    #[test]
    fn test_store_enqueue_pending_rejects_unknown_contact() {
        let f = setup_fixture();
        let err = f
            .store
            .enqueue_pending(
                "c_missing",
                "acct",
                &[bub("没有联系人", "inbound_visual", "text")],
                1000,
            )
            .unwrap_err();
        assert!(err.to_string().contains("unknown contact"), "{err}");
        let count: i64 = f
            .store
            .connection()
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM pending_replies", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn test_store_migration_upgrades_existing_v2_database_for_pending_replies() {
        let temp = TestTempDir::new();
        let state = temp.path().join("state");
        let history = state.join("history");
        fs::create_dir_all(&history).unwrap();
        let db = history.join("history.sqlite3");

        // 手工建一个只应用了 v1/v2 的老库（模拟线上已存在的库）。
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
                .unwrap();
            conn.execute(
                "CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)",
                [],
            )
            .unwrap();
            for &(version, sql) in MIGRATIONS.iter().filter(|entry| entry.0 <= 2) {
                conn.execute_batch(sql).unwrap();
                conn.execute(
                    "INSERT INTO schema_migrations(version, applied_at) VALUES (?, ?)",
                    params![version, 0],
                )
                .unwrap();
            }
        }
        {
            let conn = Connection::open(&db).unwrap();
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pending_replies')",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!exists, "老库升级前不应有 pending_replies");
        }

        // 打开即继续升级到最新版本，新表/索引可用。
        let store = HistoryStore::open(&state).unwrap();
        let cid = store
            .ensure_contact(
                "acct",
                &json!({"recipient": "老库客户", "kind": "private"}),
                true,
            )
            .unwrap();
        let ids = store
            .enqueue_pending(
                &cid,
                "acct",
                &[bub("升级后的消息", "inbound_visual", "text")],
                1000,
            )
            .unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(store.open_pending(&cid, 10).unwrap().len(), 1);

        let conn = store.connection();
        let guard = conn.lock().unwrap();
        let versions: HashSet<i64> = {
            let mut stmt = guard
                .prepare("SELECT version FROM schema_migrations")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .filter_map(Result::ok)
                .collect()
        };
        for version in [1, 2, 3, 4, 5] {
            assert!(versions.contains(&version), "missing migration {version}");
        }
        let index_exists: bool = guard
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='pending_open_once')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            index_exists,
            "pending_open_once index must exist after upgrade"
        );
    }

    #[test]
    fn test_divergent_version_five_upgrade_preserves_both_feature_histories() {
        // Model genuine deployed shapes, including rows written before the upgrade.
        for flavor in [
            "fresh",
            "v4",
            "v5_pending",
            "v5_brain",
            "v6_brain",
            "v6_both",
        ] {
            let f = setup_fixture();
            f.store
                .enqueue_pending(
                    &f.c,
                    "acct",
                    &[bub("待回复原文", "inbound_visual", "text")],
                    1234,
                )
                .unwrap();
            f.store
                .record_brain_turn_snapshot(
                    "acct",
                    "legacy_turn",
                    &f.c,
                    "original_snapshot",
                    &json!({"compiled": "原角色快照"}),
                    &["original_input".to_string()],
                    &json!({"source": "legacy"}),
                )
                .unwrap();
            let pending_survives = matches!(flavor, "fresh" | "v5_pending" | "v6_both");
            let brain_survives = matches!(flavor, "fresh" | "v5_brain" | "v6_brain" | "v6_both");
            let before: Vec<(i64, i64)> = {
                let conn = f.store.conn.lock().unwrap();
                if !pending_survives {
                    conn.execute_batch("DROP TABLE pending_replies").unwrap();
                }
                if !brain_survives {
                    conn.execute_batch("DROP TABLE brain_turns").unwrap();
                }
                let last_version = match flavor {
                    "v4" => 4,
                    "v5_pending" | "v5_brain" => 5,
                    "fresh" => 7,
                    _ => 6,
                };
                conn.execute(
                    "DELETE FROM schema_migrations WHERE version > ?",
                    [last_version],
                )
                .unwrap();
                conn.execute("UPDATE schema_migrations SET applied_at=version*1000", [])
                    .unwrap();
                let mut stmt = conn
                    .prepare("SELECT version,applied_at FROM schema_migrations ORDER BY version")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap()
            };
            // Reopen via the production entry, then repeat the upgrade to prove idempotency.
            drop(f.store);
            let store = HistoryStore::open(&f.state).unwrap();
            store.migrate().unwrap();
            let pending = store.open_pending(&f.c, 10).unwrap();
            assert_eq!(pending.len(), usize::from(pending_survives), "{flavor}");
            if pending_survives {
                assert_eq!(pending[0]["bubbles"][0]["text"], "待回复原文", "{flavor}");
                assert_eq!(pending[0]["first_seen_at"], 1234, "{flavor}");
            }
            let brain = store.get_brain_turn_detail("acct", "legacy_turn").unwrap();
            assert_eq!(brain.is_some(), brain_survives, "{flavor}");
            if let Some(brain) = brain {
                assert_eq!(brain["snapshot"]["compiled"], "原角色快照", "{flavor}");
            }
            assert!(
                store
                    .get_brain_turn_detail("other_account", "legacy_turn")
                    .unwrap()
                    .is_none()
            );
            {
                let conn = store.conn.lock().unwrap();
                for (version, stamp) in &before {
                    let after: i64 = conn
                        .query_row(
                            "SELECT applied_at FROM schema_migrations WHERE version=?",
                            [version],
                            |r| r.get(0),
                        )
                        .unwrap();
                    assert_eq!(after, *stamp, "{flavor}: migration {version} was rewritten");
                }
                let count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM schema_migrations WHERE version BETWEEN 1 AND 8",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(count, 8, "{flavor}");
                for index in [
                    "brain_turns_contact_time",
                    "pending_open_once",
                    "pending_open_idx",
                ] {
                    let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?)", [index], |r| r.get(0)).unwrap();
                    assert!(exists, "{flavor}: missing {index}");
                }
                let owner: String = conn
                    .query_row(
                        "SELECT account_id FROM contacts WHERE contact_id=?",
                        [&f.c],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(owner, "acct", "{flavor}");
            }
            store
                .enqueue_pending(
                    &f.c,
                    "acct",
                    &[bub("升级后新消息", "inbound_visual", "text")],
                    5678,
                )
                .unwrap();
            store
                .record_brain_turn_snapshot(
                    "acct",
                    "new_turn",
                    &f.c,
                    "new_snapshot",
                    &json!({"compiled":"新快照"}),
                    &[],
                    &json!({}),
                )
                .unwrap();
            assert!(
                store
                    .get_brain_turn_detail("acct", "new_turn")
                    .unwrap()
                    .is_some()
            );
            assert_eq!(
                store
                    .resolve_pending(&f.c, &["升级后新消息".to_string()], "replied", None)
                    .unwrap(),
                1
            );
        }
    }
}
