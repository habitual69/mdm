use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, TransactionBehavior};

use crate::error::{Error, Result};
use crate::same;
use crate::model::{
    dt_from_millis, EngineKind, Job, JobKind, JobPatch, JobState, now_millis,
};

pub struct Db {
    conn: Mutex<Connection>,
}

/// Where a waiting download goes in the queue.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    First,
    Last,
    /// In front of the job with this id.
    Before(String),
}

const COLUMNS: &str = "id, parent_id, url, kind, engine, state, title, output_dir, output_path, \
     format, progress, downloaded_bytes, total_bytes, speed_bps, upload_speed_bps, eta_sec, external_id, \
     error, retries, retry_at, created_at, updated_at, select_files, position, copy, temp_dir, speed_limit";

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Safe with WAL (no corruption on power loss) and avoids an fsync for
        // every progress update.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        // Tiny migration: add select_files when upgrading an older queue db.
        let has_select: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('jobs') WHERE name='select_files'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        if has_select == 0 {
            let _ = conn.execute("ALTER TABLE jobs ADD COLUMN select_files TEXT", []);
        }
        let has_upload: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('jobs') WHERE name='upload_speed_bps'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        if has_upload == 0 {
            let _ = conn.execute("ALTER TABLE jobs ADD COLUMN upload_speed_bps INTEGER", []);
        }
        for (name, kind) in [("temp_dir", "TEXT"), ("speed_limit", "INTEGER NOT NULL DEFAULT 0")] {
            let there: i64 =
                conn.query_row("SELECT count(*) FROM pragma_table_info('jobs') WHERE name = ?1", [name], |r| r.get(0))?;
            if there == 0 {
                conn.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {name} {kind}"))?;
            }
        }
        let db = Db { conn: Mutex::new(conn) };
        db.add_order_and_keys()?;
        Ok(db)
    }

    /// Migration from 0.1.0: the queue was ordered by age, and nothing was known
    /// about equal downloads.
    fn add_order_and_keys(&self) -> Result<()> {
        self.with_tx(|tx| {
            let there: i64 = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('jobs') WHERE name = 'same_key'",
                [],
                |r| r.get(0),
            )?;
            if there == 0 {
                tx.execute_batch(
                    "ALTER TABLE jobs ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
                     ALTER TABLE jobs ADD COLUMN copy INTEGER NOT NULL DEFAULT 0;
                     ALTER TABLE jobs ADD COLUMN same_key TEXT;
                     UPDATE jobs SET position = r.n FROM
                         (SELECT id, ROW_NUMBER() OVER (ORDER BY created_at, rowid) AS n FROM jobs) AS r
                         WHERE r.id = jobs.id;",
                )?;
            }
            // An older version may have added jobs since; it knows no keys.
            let new: Vec<Job> = tx
                .prepare(&format!("SELECT {COLUMNS} FROM jobs WHERE same_key IS NULL"))?
                .query_map([], Self::row_to_job)?
                .collect::<rusqlite::Result<_>>()?;
            for job in new {
                tx.execute("UPDATE jobs SET same_key = ?2 WHERE id = ?1", params![job.id, same::key(&job)])?;
            }
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS jobs_position_idx ON jobs(position);
                 CREATE INDEX IF NOT EXISTS jobs_same_idx ON jobs(same_key);",
            )
        })
    }

    pub fn open_default() -> Result<Db> {
        let dir = crate::config::data_dir();
        Db::open(&dir.join("queue.sqlite3"))
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        f(&conn).map_err(Error::from)
    }

    fn with_tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction) -> rusqlite::Result<T>) -> Result<T> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::from)?;
        let out = f(&tx).map_err(Error::from)?;
        tx.commit().map_err(Error::from)?;
        Ok(out)
    }

    /// Returns the place in the queue: the last one.
    pub fn insert_job(&self, job: &Job) -> Result<i64> {
        self.with(|c| {
            c.query_row(
                "INSERT INTO jobs (id, parent_id, url, kind, engine, state, title, output_dir, \
                 output_path, format, progress, downloaded_bytes, total_bytes, speed_bps, upload_speed_bps, eta_sec, \
                 external_id, error, retries, retry_at, created_at, updated_at, select_files, copy, same_key, temp_dir, speed_limit, position) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27, \
                 (SELECT COALESCE(MAX(position), 0) + 1 FROM jobs)) RETURNING position",
                params![
                    job.id,
                    job.parent_id,
                    job.url,
                    job.kind.as_str(),
                    job.engine.as_str(),
                    job.state.as_str(),
                    job.title,
                    job.output_dir.display().to_string(),
                    job.output_path.as_ref().map(|p| p.display().to_string()),
                    job.format,
                    job.progress as f64,
                    job.downloaded_bytes,
                    job.total_bytes,
                    job.speed_bps,
                    job.upload_speed_bps,
                    job.eta_sec,
                    job.external_id,
                    job.error,
                    job.retries,
                    job.retry_at,
                    job.created_at.timestamp_millis(),
                    job.updated_at.timestamp_millis(),
                    job.select_files.as_ref().map(|l| serde_json::to_string(l).unwrap_or_default()),
                    job.copy,
                    same::key(job),
                    job.temp_dir.as_ref().map(|p| p.display().to_string()),
                    job.speed_limit,
                ],
                |r| r.get(0),
            )
        })
    }

    fn row_to_job(r: &rusqlite::Row) -> rusqlite::Result<Job> {
        let kind: String = r.get("kind")?;
        let engine: String = r.get("engine")?;
        let state: String = r.get("state")?;
        let out_dir: String = r.get("output_dir")?;
        let out_path: Option<String> = r.get("output_path")?;
        let created: i64 = r.get("created_at")?;
        let updated: i64 = r.get("updated_at")?;
        Ok(Job {
            id: r.get("id")?,
            parent_id: r.get("parent_id")?,
            url: r.get("url")?,
            kind: JobKind::parse(&kind).unwrap_or(JobKind::Video),
            engine: engine.parse_or_default(),
            state: JobState::parse(&state).unwrap_or(JobState::Failed),
            title: r.get("title")?,
            output_dir: PathBuf::from(out_dir),
            output_path: out_path.map(PathBuf::from),
            format: r.get("format")?,
            progress: r.get::<_, f64>("progress")? as f32,
            downloaded_bytes: r.get("downloaded_bytes")?,
            total_bytes: r.get("total_bytes")?,
            speed_bps: r.get("speed_bps")?,
            upload_speed_bps: r.get("upload_speed_bps").ok().flatten(),
            eta_sec: r.get("eta_sec")?,
            external_id: r.get("external_id")?,
            error: r.get("error")?,
            retries: r.get("retries")?,
            retry_at: r.get("retry_at")?,
            position: r.get("position")?,
            temp_dir: r.get::<_, Option<String>>("temp_dir")?.map(PathBuf::from),
            speed_limit: r.get("speed_limit")?,
            copy: r.get("copy")?,
            created_at: dt_from_millis(created),
            updated_at: dt_from_millis(updated),
            select_files: r
                .get::<_, Option<String>>("select_files")?
                .and_then(|s| serde_json::from_str::<Vec<i64>>(&s).ok()),
        })
    }

    pub fn get_job(&self, id: &str) -> Result<Option<Job>> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM jobs WHERE id = ?1"),
                params![id],
                Self::row_to_job,
            )
            .optional()
        })
    }

    pub fn list_jobs(&self, states: Option<&[JobState]>) -> Result<Vec<Job>> {
        self.list_jobs_page(states, None, 0)
    }

    /// Newest first; `limit: None` returns everything after `offset`.
    pub fn list_jobs_page(
        &self,
        states: Option<&[JobState]>,
        limit: Option<u32>,
        offset: u32,
    ) -> Result<Vec<Job>> {
        self.with(|c| {
            let (where_sql, values): (String, Vec<Sql>) = match states {
                None => (String::new(), Vec::new()),
                Some([]) => (String::new(), Vec::new()),
                Some(list) => {
                    let marks: Vec<&str> = list.iter().map(|_| "?").collect();
                    (
                        format!(" WHERE state IN ({})", marks.join(",")),
                        list.iter().map(|s| Sql::Text(s.as_str().into())).collect(),
                    )
                }
            };
            let sql = format!(
                "SELECT {COLUMNS} FROM jobs{where_sql} ORDER BY created_at DESC, rowid DESC \
                 LIMIT {} OFFSET {offset}",
                limit.map_or(-1, i64::from)
            );
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt
                .query_map(params_from_iter(values.iter()), Self::row_to_job)?
                .collect::<rusqlite::Result<Vec<Job>>>()?;
            Ok(rows)
        })
    }

    /// Jobs that download the same as `job`, newest first. Failed ones are no
    /// reason not to try again.
    pub fn same_as(&self, job: &Job) -> Result<Vec<Job>> {
        self.with(|c| {
            c.prepare(&format!(
                "SELECT {COLUMNS} FROM jobs WHERE same_key = ?1 AND state != 'failed' \
                 ORDER BY created_at DESC, rowid DESC"
            ))?
            .query_map(params![same::key(job)], Self::row_to_job)?
            .collect()
        })
    }

    /// Give a waiting job another place. `false` when it, or the one it should
    /// go before, does not wait any more.
    pub fn move_queued(&self, id: &str, place: &Place) -> Result<bool> {
        self.with_tx(|tx| {
            let queue: Vec<(String, i64)> = tx
                .prepare("SELECT id, position FROM jobs WHERE state = 'queued' ORDER BY position, created_at, rowid")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            // The places stay the same, only who has them changes: paused jobs
            // in between keep theirs.
            let mut places: Vec<i64> = queue.iter().map(|(_, p)| *p).collect();
            for i in 1..places.len() {
                places[i] = places[i].max(places[i - 1] + 1);
            }
            let mut ids: Vec<&str> = queue.iter().map(|(id, _)| id.as_str()).collect();
            let Some(from) = ids.iter().position(|i| *i == id) else { return Ok(false) };
            ids.remove(from);
            let to = match place {
                Place::First => 0,
                Place::Last => ids.len(),
                Place::Before(other) => match ids.iter().position(|i| i == other) {
                    Some(at) => at,
                    None => return Ok(false),
                },
            };
            ids.insert(to, id);
            for ((id, new), (old_id, old)) in ids.iter().zip(&places).zip(&queue) {
                if id != old_id || new != old {
                    tx.execute("UPDATE jobs SET position = ?2 WHERE id = ?1", params![id, new])?;
                }
            }
            if *place == Place::First {
                // "Next" also ends the wait after a failure.
                tx.execute("UPDATE jobs SET retry_at = NULL, error = NULL WHERE id = ?1", params![id])?;
            }
            Ok(true)
        })
    }

    /// Atomically claim the first eligible queued job and mark it running.
    pub fn claim_next_queued(&self) -> Result<Option<Job>> {
        let now = now_millis();
        self.with_tx(|tx| {
            let job = tx
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM jobs WHERE state = 'queued' \
                         AND (retry_at IS NULL OR retry_at <= ?1) \
                         ORDER BY position ASC, created_at ASC, rowid ASC LIMIT 1"
                    ),
                    params![now],
                    Self::row_to_job,
                )
                .optional()?;
            if let Some(mut j) = job {
                let now = now_millis();
                tx.execute(
                    "UPDATE jobs SET state = 'running', retry_at = NULL, updated_at = ?2 WHERE id = ?1",
                    params![j.id, now],
                )?;
                j.state = JobState::Running;
                j.updated_at = dt_from_millis(now);
                Ok(Some(j))
            } else {
                Ok(None)
            }
        })
    }

    pub fn count_running(&self) -> Result<i64> {
        self.with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM jobs WHERE state = 'running'",
                [],
                |r| r.get(0),
            )
        })
    }

    pub fn count_queued(&self) -> Result<i64> {
        self.with(|c| {
            c.query_row("SELECT COUNT(*) FROM jobs WHERE state = 'queued'", [], |r| r.get(0))
        })
    }

    pub fn apply_patch(&self, patch: &JobPatch) -> Result<Option<Job>> {
        let id = patch.id.clone();
        let patched_job = self.with(|c| {
            let mut sets: Vec<String> = Vec::new();
            let mut values: Vec<Sql> = Vec::new();
            let mut push = |col: &str, v: Sql, sets: &mut Vec<String>| {
                values.push(v);
                sets.push(format!("{} = ?{}", col, values.len()));
            };

            if let Some(s) = patch.state {
                push("state", Sql::Text(s.as_str().into()), &mut sets);
                if s == JobState::Done {
                    // Nothing there belongs to this job any more.
                    push("temp_dir", Sql::Null, &mut sets);
                }
            }
            if let Some(t) = patch.title.clone() {
                push("title", Sql::Text(t), &mut sets);
            }
            if let Some(p) = patch.progress {
                push("progress", Sql::Real(p as f64), &mut sets);
            }
            if let Some(v) = patch.downloaded_bytes {
                push("downloaded_bytes", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.total_bytes {
                push("total_bytes", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.speed_bps {
                push("speed_bps", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.upload_speed_bps {
                push("upload_speed_bps", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.eta_sec {
                push("eta_sec", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.external_id.clone() {
                push("external_id", Sql::Text(v), &mut sets);
            }
            if let Some(v) = patch.error.clone() {
                push("error", Sql::Text(v), &mut sets);
            }
            if patch.clear_error {
                push("error", Sql::Null, &mut sets);
            }
            if let Some(v) = patch.output_path.clone() {
                push("output_path", Sql::Text(v.display().to_string()), &mut sets);
            }
            if let Some(v) = patch.output_dir.clone() {
                push("output_dir", Sql::Text(v.display().to_string()), &mut sets);
            }
            if let Some(v) = patch.speed_limit {
                push("speed_limit", Sql::Integer(v), &mut sets);
            }
            if let Some(v) = patch.retries {
                push("retries", Sql::Integer(v), &mut sets);
            }
            if patch.bump_retries {
                sets.push("retries = retries + 1".into());
            }
            if let Some(v) = patch.retry_at {
                match v {
                    Some(ts) => push("retry_at", Sql::Integer(ts), &mut sets),
                    None => push("retry_at", Sql::Null, &mut sets),
                }
            }

            if sets.is_empty() {
                return Ok(None);
            }
            values.push(Sql::Integer(patch.updated_at.unwrap_or_else(now_millis)));
            values.push(Sql::Text(id.clone()));
            let sql = format!(
                "UPDATE jobs SET {}, updated_at = ?{} WHERE id = ?{}",
                sets.join(", "),
                values.len() - 1,
                values.len()
            );
            let n = c.execute(&sql, params_from_iter(values.iter()))?;
            Ok((n > 0).then_some(()))
        })?;
        if patched_job.is_some() {
            self.get_job(&id)
        } else {
            Ok(None)
        }
    }

    pub fn delete_job(&self, id: &str) -> Result<bool> {
        self.with(|c| {
            let n = c.execute("DELETE FROM jobs WHERE id = ?1", params![id])?;
            Ok(n > 0)
        })
    }

    /// At daemon startup: rows left in Running/PostProcess from a previous
    /// session go back to Queued so they resume.
    pub fn reset_stale_running(&self) -> Result<usize> {
        self.with(|c| {
            let n = c.execute(
                "UPDATE jobs SET state = 'queued', retry_at = NULL, updated_at = ?1 \
                 WHERE state IN ('running')",
                params![now_millis()],
            )?;
            Ok(n)
        })
    }

}

trait ParseEngineK {
    fn parse_or_default(&self) -> EngineKind;
}
impl ParseEngineK for String {
    fn parse_or_default(&self) -> EngineKind {
        if self == EngineKind::Aria2.as_str() {
            EngineKind::Aria2
        } else {
            EngineKind::Ytdlp
        }
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    parent_id TEXT,
    url TEXT NOT NULL,
    kind TEXT NOT NULL,
    engine TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    title TEXT,
    output_dir TEXT NOT NULL,
    output_path TEXT,
    format TEXT NOT NULL DEFAULT 'best',
    progress REAL NOT NULL DEFAULT 0,
    downloaded_bytes INTEGER,
    total_bytes INTEGER,
    speed_bps INTEGER,
    upload_speed_bps INTEGER,
    eta_sec INTEGER,
    external_id TEXT,
    error TEXT,
    retries INTEGER NOT NULL DEFAULT 0,
    retry_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    select_files TEXT
);
CREATE INDEX IF NOT EXISTS jobs_state_idx ON jobs(state);
CREATE INDEX IF NOT EXISTS jobs_created_idx ON jobs(created_at);
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_db(tag: &str) -> Db {
        let mut name = format!("mdm_test_{}_", tag);
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        name.push_str(&seed.to_string());
        Db::open(&std::env::temp_dir().join(name)).unwrap()
    }

    #[test]
    fn insert_get_list_roundtrip() {
        let db = tmp_db("roundtrip");
        let job = Job::new(
            "https://example.com/video",
            JobKind::Video,
            PathBuf::from("/tmp/mdl"),
            "best".into(),
        );
        db.insert_job(&job).unwrap();
        let got = db.get_job(&job.id).unwrap().unwrap();
        assert_eq!(got.url, job.url);
        assert_eq!(got.kind, job.kind);
        assert_eq!(got.state, JobState::Queued);
        let list = db.list_jobs(None).unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn claim_and_patch_states() {
        let db = tmp_db("claim");
        let a = Job::new("a", JobKind::Direct, PathBuf::from("/tmp"), "best".into());
        let b = Job::new("b", JobKind::Video, PathBuf::from("/tmp"), "best".into());
        db.insert_job(&a).unwrap();
        db.insert_job(&b).unwrap();

        let claimed = db.claim_next_queued().unwrap().unwrap();
        assert_eq!(claimed.id, a.id); // created first unless identical millis; rowid tiebreak
        assert_eq!(claimed.state, JobState::Running);

        let mut patch = JobPatch::with_state(JobState::Paused);
        patch.id = claimed.id.clone();
        patch.progress = Some(0.5);
        let updated = db.apply_patch(&patch).unwrap().unwrap();
        assert_eq!(updated.state, JobState::Paused);
        assert!((updated.progress - 0.5).abs() < 1e-6);

        // b is still queued -> second claim returns it.
        let claimed_b = db.claim_next_queued().unwrap().unwrap();
        assert_eq!(claimed_b.id, b.id);
        assert_eq!(claimed_b.state, JobState::Running);
        assert!(db.claim_next_queued().unwrap().is_none());
    }

    #[test]
    fn pages_are_newest_first_and_filterable() {
        let db = tmp_db("pages");
        for i in 0..5 {
            let job = Job::new(format!("u{i}"), JobKind::Direct, "/tmp".into(), "best".into());
            db.insert_job(&job).unwrap();
        }
        let page: Vec<_> =
            db.list_jobs_page(None, Some(2), 1).unwrap().into_iter().map(|j| j.url).collect();
        assert_eq!(page, ["u3", "u2"]);
        db.claim_next_queued().unwrap();
        assert_eq!(db.list_jobs_page(Some(&[JobState::Running]), None, 0).unwrap().len(), 1);
        assert_eq!(db.list_jobs(None).unwrap().len(), 5);
    }

    #[test]
    fn the_queue_can_be_reordered() {
        let db = tmp_db("order");
        let jobs: Vec<Job> = (0..4).map(|i| Job::new(format!("u{i}"), JobKind::Direct, "/tmp".into(), "best".into())).collect();
        for j in &jobs {
            db.insert_job(j).unwrap();
        }
        // A paused job in between keeps its place.
        db.apply_patch(&JobPatch::for_id(&jobs[1].id, JobState::Paused)).unwrap();
        let order = || {
            let mut l = db.list_jobs(Some(&[JobState::Queued, JobState::Paused])).unwrap();
            l.sort_by_key(|j| j.position);
            l.into_iter().map(|j| j.url).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(order(), "u0 u1 u2 u3");
        assert!(db.move_queued(&jobs[3].id, &Place::Before(jobs[2].id.clone())).unwrap());
        assert_eq!(order(), "u0 u1 u3 u2");
        assert!(db.move_queued(&jobs[0].id, &Place::Last).unwrap());
        assert_eq!(order(), "u3 u1 u2 u0");
        let mut wait = JobPatch::for_id(&jobs[0].id, JobState::Queued);
        wait.retry_at = Some(Some(now_millis() + 60_000));
        db.apply_patch(&wait).unwrap();
        assert!(db.move_queued(&jobs[0].id, &Place::First).unwrap());
        assert_eq!(order(), "u0 u1 u3 u2");
        assert_eq!(db.claim_next_queued().unwrap().unwrap().url, "u0", "next, without waiting any longer");
        assert!(!db.move_queued(&jobs[0].id, &Place::First).unwrap(), "runs already");
        assert!(!db.move_queued(&jobs[3].id, &Place::Before(jobs[1].id.clone())).unwrap(), "paused");
        assert_eq!(db.claim_next_queued().unwrap().unwrap().url, "u3");
        // New ones go to the end.
        db.insert_job(&Job::new("u4", JobKind::Direct, "/tmp".into(), "best".into())).unwrap();
        assert_eq!(order(), "u1 u2 u4");
    }

    #[test]
    fn a_list_of_version_0_1_0_gets_order_and_keys() {
        let path = std::env::temp_dir().join(format!("mdm_test_old_{}", uuid::Uuid::new_v4()));
        let old = Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        for (id, at) in [("b", 2), ("a", 1), ("c", 3)] {
            old.execute(
                "INSERT INTO jobs (id, url, kind, engine, output_dir, created_at, updated_at) \
                 VALUES (?1, 'https://e.com/' || ?1, 'direct', 'aria2', '/tmp', ?2, ?2)",
                params![id, at],
            )
            .unwrap();
        }
        drop(old);
        for _ in 0..2 {
            let db = Db::open(&path).unwrap();
            let mut jobs = db.list_jobs(None).unwrap();
            jobs.sort_by_key(|j| j.position);
            assert_eq!(jobs.iter().map(|j| (j.id.as_str(), j.position)).collect::<Vec<_>>(), [("a", 1), ("b", 2), ("c", 3)]);
            assert_eq!(db.same_as(&jobs[0]).unwrap().len(), 1);
        }
    }

    #[test]
    fn retry_at_is_respected() {
        let db = tmp_db("retry");
        let a = Job::new("a", JobKind::Direct, PathBuf::from("/tmp"), "best".into());
        db.insert_job(&a).unwrap();
        // Future retry_at: not claimable.
        let mut patch = JobPatch::with_state(JobState::Queued);
        patch.id = a.id.clone();
        patch.retry_at = Some(Some(now_millis() + 10_000));
        db.apply_patch(&patch).unwrap();
        assert!(db.claim_next_queued().unwrap().is_none());
        // Queued without retry_at: claimable.
        let mut patch2 = JobPatch::with_state(JobState::Queued);
        patch2.id = a.id.clone();
        patch2.retry_at = Some(None);
        db.apply_patch(&patch2).unwrap();
        assert!(db.claim_next_queued().unwrap().is_some());
    }
}
