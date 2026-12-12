//! A chat grant allows a fixed number of attempts at one local request.
//! An older service sees no app key for it, even after a downgrade.

use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;

use super::{hash_key, now_unix, random_base32, Result, Store, StoreError, DAY, MAX_KEY_DAYS};

pub const PREFIX: &str = "6529task_";

pub(super) fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_grants (
            id INTEGER PRIMARY KEY,
            key_hash BLOB NOT NULL UNIQUE CHECK(length(key_hash) = 32),
            request_hash BLOB NOT NULL CHECK(length(request_hash) = 32),
            model TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL CHECK(expires_at > created_at),
            revoked_at INTEGER,
            uses_left INTEGER NOT NULL CHECK(uses_left BETWEEN 0 AND 65535)
        ) STRICT;",
    )?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGrant {
    pub id: i64,
    pub model: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub revoked_at: Option<i64>,
    pub uses_left: u16,
}

fn fresh_key() -> String {
    format!("{PREFIX}{}", random_base32(32))
}

impl Store {
    pub fn create_chat_grant(
        &self,
        model: &str,
        request: &[u8; 32],
        uses: u16,
        expires_at: i64,
    ) -> Result<(i64, String)> {
        let key = fresh_key();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_unix();
        if now == 0 || expires_at <= now || expires_at > now + MAX_KEY_DAYS * DAY {
            return Err(StoreError::Invalid("give an expiry in the next 90 days".into()));
        }
        if uses == 0 || model.trim().is_empty() {
            return Err(StoreError::Invalid("give a model and at least one use".into()));
        }
        tx.execute(
            "INSERT INTO chat_grants (key_hash, request_hash, model, created_at, expires_at, uses_left)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![hash_key(&key), request, model, now, expires_at, uses],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok((id, key))
    }

    pub fn chat_grants(&self) -> Result<Vec<ChatGrant>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT id, model, created_at, expires_at, revoked_at, uses_left FROM chat_grants ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok(ChatGrant {
                id: r.get(0)?,
                model: r.get(1)?,
                created_at: r.get(2)?,
                expires_at: r.get(3)?,
                revoked_at: r.get(4)?,
                uses_left: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn revoke_chat_grant(&self, id: i64) -> Result<()> {
        let count = self
            .conn()
            .execute("UPDATE chat_grants SET revoked_at = coalesce(revoked_at, unixepoch()) WHERE id = ?1", [id])?;
        if count == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub fn rotate_chat_grant(&self, id: i64) -> Result<String> {
        let key = fresh_key();
        let count = self.conn().execute(
            "UPDATE chat_grants SET key_hash = ?1 WHERE id = ?2 AND revoked_at IS NULL
             AND unixepoch() >= created_at AND unixepoch() < expires_at AND uses_left > 0",
            params![hash_key(&key), id],
        )?;
        if count == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(key)
    }

    /// Reject unknown callers before reading their bodies. Only
    /// `take_chat_use` can admit a request.
    pub fn chat_grant_live(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn()
            .prepare(
                "SELECT 1 FROM chat_grants WHERE key_hash = ?1 AND revoked_at IS NULL AND uses_left > 0
             AND unixepoch() >= created_at AND unixepoch() < expires_at",
            )?
            .exists([hash_key(key)])?)
    }

    /// One writer checks the clock after it has the lock. Commit the debit
    /// before the engine can start, even across two service processes.
    pub fn take_chat_use(&self, key: &str, request: &[u8; 32]) -> Result<bool> {
        if !key.starts_with(PREFIX) {
            return Ok(false);
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claimed = tx.execute(
            "UPDATE chat_grants SET uses_left = uses_left - 1
             WHERE key_hash = ?1 AND request_hash = ?2 AND revoked_at IS NULL AND uses_left > 0
             AND unixepoch() >= created_at AND unixepoch() < expires_at",
            params![hash_key(key), request],
        )?;
        tx.commit()?;
        Ok(claimed == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn an_upgrade_keeps_old_keys_and_a_restart_keeps_the_debit() {
        let path = std::env::temp_dir().join(format!("grant-{}.sqlite", random_base32(12)));
        let now = now_unix();
        let db = Store::open(&path).unwrap();
        let old = db
            .create_key(
                crate::NewKey {
                    name: "old".into(),
                    models: Some(vec!["one".into()]),
                    origins: vec![],
                    expires_at: now + 60,
                    sessions: false,
                    mcp: false,
                },
                now,
            )
            .unwrap();
        db.conn().execute_batch("DROP TABLE chat_grants;").unwrap();
        drop(db);
        let db = Store::open(&path).unwrap();
        assert_eq!(db.check_key(&old.key, now).unwrap(), Some(old.info));
        let (id, key) = db.create_chat_grant("one", &[42; 32], 3, now + 60).unwrap();
        assert!(db.check_key(&key, now).unwrap().is_none());
        assert_eq!(db.list_keys().unwrap().len(), 1);
        assert!(!db.take_chat_use(&key, &[0; 32]).unwrap());
        assert!(!db.take_chat_use(&old.key, &[42; 32]).unwrap());
        assert!(db.take_chat_use(&key, &[42; 32]).unwrap());
        let replacement = db.rotate_chat_grant(id).unwrap();
        assert!(!db.take_chat_use(&key, &[42; 32]).unwrap());
        drop(db);
        let db = Store::open(&path).unwrap();
        let grants = db.chat_grants().unwrap();
        assert_eq!((grants[0].uses_left, grants[0].expires_at), (2, now + 60));
        assert!(db.take_chat_use(&replacement, &[42; 32]).unwrap());
        assert!(db.chat_grant_live(&replacement).unwrap());
        db.revoke_chat_grant(id).unwrap();
        assert!(!db.chat_grant_live(&replacement).unwrap());
        drop(db);
        let db = Store::open(&path).unwrap();
        assert!(!db.take_chat_use(&replacement, &[42; 32]).unwrap());
        assert!(db.rotate_chat_grant(id).is_err());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_one_database_writer_gets_the_last_use() {
        let path = std::env::temp_dir().join(format!("grant-{}.sqlite", random_base32(12)));
        let db = Store::open(&path).unwrap();
        let (id, key) = db.create_chat_grant("one", &[5; 32], 1, now_unix() + 60).unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let peer = Store::open(&path).unwrap();
                let start = barrier.clone();
                let token = key.clone();
                std::thread::spawn(move || {
                    start.wait();
                    peer.take_chat_use(&token, &[5; 32]).unwrap()
                })
            })
            .collect();
        let count = threads.into_iter().map(|t| usize::from(t.join().unwrap())).sum::<usize>();
        assert_eq!(count, 1);
        assert!(db.rotate_chat_grant(id).is_err());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_grant_stops_at_expiry_and_before_its_start() {
        let db = Store::open_in_memory().unwrap();
        let now = now_unix();
        for (uses, expiry) in [(0, now + 60), (1, now), (1, now + 91 * DAY)] {
            assert!(db.create_chat_grant("one", &[2; 32], uses, expiry).is_err());
        }
        let (id, key) = db.create_chat_grant("one", &[2; 32], 10, now + 60).unwrap();
        for (start, end) in [(now - 1, now), (now + 30, now + 60)] {
            db.conn().execute("UPDATE chat_grants SET created_at=?1, expires_at=?2", params![start, end]).unwrap();
            assert!(!db.take_chat_use(&key, &[2; 32]).unwrap());
            assert!(db.rotate_chat_grant(id).is_err());
        }
    }
}
