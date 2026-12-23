use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, Row, params};
use slm_api::protocol::{Flags, Session, Weighting};
use slm_api::{Level, Stats};

pub use rusqlite::Error;

/// Single readings are deleted after this time, the minutes are kept.
pub const RETENTION_DAYS: u32 = 90;

const SCHEMA: &str = "
CREATE TABLE samples (            -- every reading
    time_ms INTEGER PRIMARY KEY,  -- UTC
    tenths_db INTEGER NOT NULL,
    flags INTEGER NOT NULL        -- as sent by the meter, see docs/PROTOCOL.md
);
CREATE TABLE minutes (            -- summary, without readings taken with MAX hold
    minute INTEGER NOT NULL,      -- minutes since 1970 UTC
    weighting TEXT NOT NULL,
    count INTEGER NOT NULL,
    energy REAL NOT NULL,         -- sum of 10^(L/10); Leq = 10*log10(energy/count)
    min_tenths INTEGER NOT NULL,
    max_tenths INTEGER NOT NULL,
    PRIMARY KEY (minute, weighting)
) WITHOUT ROWID;
CREATE TABLE events (
    time_ms INTEGER NOT NULL,
    kind TEXT NOT NULL,
    detail TEXT NOT NULL
);
CREATE INDEX events_time ON events (time_ms);
CREATE TABLE recordings (         -- downloaded from the memory of the meter
    start_s INTEGER,              -- clock of the meter, no time zone, NULL if not set
    interval_s INTEGER NOT NULL,
    flags INTEGER NOT NULL,
    samples BLOB NOT NULL,        -- 16 bit little endian, 0.05 dB
    imported_ms INTEGER NOT NULL,
    UNIQUE (start_s, interval_s, flags, samples)
);
PRAGMA user_version = 1;
";

/// Something that happened, such as a lost connection.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    pub time: f64,
    pub kind: String,
    pub detail: String,
}

/// Statistics of a span of time.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Start in seconds since 1970 UTC.
    pub start: f64,
    pub weighting: Weighting,
    pub stats: Stats,
}

/// The database.
pub struct Store {
    db: Mutex<Connection>,
}

fn ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

impl Store {
    /// Opens or creates the database file.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::new(Connection::open(path)?)
    }

    /// A database that is lost at the end, for the simulated meter and tests.
    pub fn in_memory() -> Result<Self, Error> {
        Self::new(Connection::open_in_memory()?)
    }

    fn new(db: Connection) -> Result<Self, Error> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        // readings are written all the time: do not wait for the disk each time
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        match db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? {
            0 => db.execute_batch(&format!("BEGIN; {SCHEMA} COMMIT;"))?,
            1 => {}
            _ => return Err(Error::InvalidQuery),
        }
        Ok(Self { db: Mutex::new(db) })
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add_level(&self, level: &Level) -> Result<(), Error> {
        let mut db = self.db();
        let t = db.transaction()?;
        t.prepare_cached("INSERT OR REPLACE INTO samples VALUES (?1, ?2, ?3)")?
            .execute(params![ms(level.time), level.tenths_db, level.flags.to_byte()])?;
        if level.is_measurement() {
            let s = Stats::of(level);
            t.prepare_cached(
                "INSERT INTO minutes VALUES (?1, ?2, 1, ?3, ?4, ?4)
                 ON CONFLICT DO UPDATE SET count = count + 1, energy = energy + excluded.energy,
                 min_tenths = min(min_tenths, excluded.min_tenths),
                 max_tenths = max(max_tenths, excluded.max_tenths)",
            )?
            .execute(params![
                (level.time / 60.0).floor() as i64,
                level.flags.weighting.as_str(),
                s.energy,
                level.tenths_db
            ])?;
        }
        t.commit()
    }

    pub fn log(&self, time: f64, kind: &str, detail: &str) -> Result<(), Error> {
        self.db()
            .execute("INSERT INTO events VALUES (?1, ?2, ?3)", params![ms(time), kind, detail])
            .map(drop)
    }

    /// Stores recordings that are not known yet and returns their number.
    pub fn add_recordings(&self, time: f64, sessions: &[Session]) -> Result<usize, Error> {
        let mut db = self.db();
        let t = db.transaction()?;
        let mut new = 0;
        for s in sessions {
            let start = s.start.map(|d| d.to_seconds());
            let samples: Vec<u8> = s.samples.iter().flat_map(|x| x.0.to_le_bytes()).collect();
            // NULL never equals NULL, so UNIQUE alone does not cover an unknown start
            new += t.execute(
                "INSERT INTO recordings SELECT ?1, ?2, ?3, ?4, ?5 WHERE NOT EXISTS
                 (SELECT 1 FROM recordings WHERE start_s IS ?1 AND interval_s = ?2
                  AND flags = ?3 AND samples = ?4)",
                params![start, s.interval_s, s.flags.to_byte(), samples, ms(time)],
            )?;
        }
        t.commit()?;
        Ok(new)
    }

    /// The newest readings in the span, oldest first.
    pub fn levels(&self, from: f64, to: f64, limit: u32) -> Result<Vec<Level>, Error> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT * FROM (SELECT time_ms, tenths_db, flags FROM samples
             WHERE time_ms >= ?1 AND time_ms < ?2 ORDER BY time_ms DESC LIMIT ?3)
             ORDER BY time_ms",
        )?;
        let level = |r: &Row| {
            Ok(Level {
                time: r.get::<_, i64>(0)? as f64 / 1000.0,
                tenths_db: r.get(1)?,
                flags: Flags::from_byte(r.get(2)?),
            })
        };
        query.query_map(params![ms(from), ms(to), limit], level)?.collect()
    }

    /// Statistics per weighting. `from` and `to` are rounded down to whole
    /// minutes. With `step` in minutes, there is one result per step.
    pub fn stats(&self, from: f64, to: f64, step: Option<u32>) -> Result<Vec<Bucket>, Error> {
        let (from, to) = ((from / 60.0).floor() as i64, (to / 60.0).floor() as i64);
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT min(minute), weighting, sum(count), sum(energy), min(min_tenths),
             max(max_tenths), CASE WHEN ?3 = 0 THEN ?1 ELSE minute / ?3 * ?3 END AS start
             FROM minutes WHERE minute >= ?1 AND minute < ?2
             GROUP BY start, weighting ORDER BY start, weighting",
        )?;
        let bucket = |r: &Row| {
            Ok(Bucket {
                start: r.get::<_, i64>(6)? as f64 * 60.0,
                weighting: if r.get::<_, String>(1)? == "C" { Weighting::C } else { Weighting::A },
                stats: Stats {
                    count: r.get::<_, i64>(2)? as u64,
                    energy: r.get(3)?,
                    min_tenths: r.get(4)?,
                    max_tenths: r.get(5)?,
                },
            })
        };
        query.query_map(params![from, to, step.unwrap_or(0)], bucket)?.collect()
    }

    pub fn events(&self, from: f64, to: f64) -> Result<Vec<LogEntry>, Error> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT time_ms, kind, detail FROM events WHERE time_ms >= ?1 AND time_ms < ?2
             ORDER BY time_ms, rowid LIMIT 10000",
        )?;
        let entry = |r: &Row| {
            Ok(LogEntry {
                time: r.get::<_, i64>(0)? as f64 / 1000.0,
                kind: r.get(1)?,
                detail: r.get(2)?,
            })
        };
        query.query_map(params![ms(from), ms(to)], entry)?.collect()
    }

    /// Deletes single readings after [`RETENTION_DAYS`].
    pub fn prune(&self, now: f64) -> Result<usize, Error> {
        let limit = now - f64::from(RETENTION_DAYS) * 86_400.0;
        self.db().execute("DELETE FROM samples WHERE time_ms < ?1", [ms(limit)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::{DateTime, Sample};

    fn level(time: f64, tenths_db: i16, flags: u8) -> Level {
        Level { time, tenths_db, flags: Flags::from_byte(flags) }
    }

    #[test]
    fn averages_of_minutes_add_up() {
        let s = Store::in_memory().unwrap();
        for l in [level(60.0, 600, 0), level(61.0, 800, 0), level(130.0, 700, 0)] {
            s.add_level(&l).unwrap();
        }
        s.add_level(&level(131.0, 900, 0x10)).unwrap(); // dB(C)
        s.add_level(&level(132.0, 1200, 0x20)).unwrap(); // MAX hold
        let all = s.stats(0.0, 600.0, None).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            (all[0].weighting, all[0].stats.count, all[0].stats.max()),
            (Weighting::A, 3, 80.0)
        );
        let exact = 10.0 * ((1e6 + 1e8 + 1e7) / 3.0f64).log10();
        assert!((all[0].stats.leq() - exact).abs() < 1e-9);
        let steps = s.stats(0.0, 600.0, Some(1)).unwrap();
        let starts: Vec<_> = steps.iter().map(|b| (b.start, b.weighting.as_str())).collect();
        assert_eq!(starts, [(60.0, "A"), (120.0, "A"), (120.0, "C")]);
        assert_eq!(s.levels(0.0, 600.0, 2).unwrap().len(), 2);
        assert_eq!(s.levels(130.0, 131.0, 9).unwrap(), [level(130.0, 700, 0)]);
    }

    #[test]
    fn recordings_are_stored_once() {
        let s = Store::in_memory().unwrap();
        let session = |start| Session {
            flags: Flags::from_byte(0x40),
            start,
            interval_s: 1,
            samples: vec![Sample(1000), Sample(1100)],
        };
        let list = [session(DateTime::new(2025, 1, 1, 0, 0, 0)), session(None)];
        assert_eq!(s.add_recordings(1.0, &list).unwrap(), 2);
        assert_eq!(s.add_recordings(2.0, &list).unwrap(), 0);
    }

    #[test]
    fn old_readings_are_deleted_but_their_minutes_stay() {
        let s = Store::in_memory().unwrap();
        s.add_level(&level(60.0, 500, 0)).unwrap();
        let later = f64::from(RETENTION_DAYS + 1) * 86_400.0;
        s.add_level(&level(later, 500, 0)).unwrap();
        assert_eq!(s.prune(later).unwrap(), 1);
        assert_eq!(s.stats(0.0, later + 60.0, None).unwrap()[0].stats.count, 2);
    }

    #[test]
    fn a_database_can_be_opened_again() {
        let path = std::env::temp_dir().join(format!("slm-store-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Store::open(&path).unwrap().log(5.0, "test", "x").unwrap();
        assert_eq!(Store::open(&path).unwrap().events(0.0, 10.0).unwrap().len(), 1);
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", path.display()));
        }
    }
}
