//! The GUI owns the ledger while visible. The daemon takes short leases
//! between windows and never creates history for a discovery-only user.
use super::*;
use crate::discovery::{
    INTERVAL,
    networks::{Interface, discover},
};
use std::{io, path::Path};

pub fn interface(info: &Interface) -> Option<Reading> {
    if info.internal {
        return None;
    }
    Some(Reading {
        key: Key {
            link: info.name.clone(),
            kind: info.kind.clone(),
            app: String::new(),
        },
        generation: info.index?.into(),
        bytes: info.counters?,
    })
}

#[derive(Default)]
struct Recorder {
    epoch: Option<i64>,
    ledger: Ledger,
}

impl Recorder {
    fn tick(
        &mut self,
        dir: &Path,
        sample: impl FnOnce() -> io::Result<Vec<Interface>>,
    ) -> Result<()> {
        let path = dir.join("usage.sqlite3");
        if !path.is_file() {
            *self = Self::default();
            return Ok(());
        }
        let lock = File::options().write(true).open(dir.join("usage.lock"))?;
        if let Err(e) = lock.try_lock() {
            *self = Self::default();
            return match e {
                std::fs::TryLockError::WouldBlock => Ok(()),
                _ => Err(e.into()),
            };
        }
        let mut db =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        use rusqlite::OptionalExtension;
        let ready = db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='collection'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !ready {
            *self = Self::default();
            return Ok(());
        }
        let (enabled,epoch):(bool,i64)=db.query_row("SELECT enabled AND background,epoch FROM collection JOIN preferences USING(id) WHERE id=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if !enabled {
            *self = Self::default();
            return Ok(());
        }
        let day = today();
        if self.epoch != Some(epoch) {
            self.ledger = Ledger::load(&db, day)?;
            self.epoch = Some(epoch);
        }
        let readings = sample()?.iter().filter_map(interface).collect();
        if let Some(change) = self.ledger.sample(day, readings) {
            save(&mut db, change)?;
        }
        Ok(())
    }
}

pub fn start() -> io::Result<()> {
    let Some(dir) = data_dir() else {
        return Ok(());
    };
    thread::Builder::new()
        .name("lane-background".into())
        .spawn(move || {
            let mut recorder = Recorder::default();
            let mut failed = false;
            loop {
                if let Err(e) = recorder.tick(&dir, discover) {
                    if !failed {
                        eprintln!("Lane background recording: {e}");
                    }
                    failed = true;
                    recorder = Recorder::default();
                } else {
                    failed = false;
                }
                thread::sleep(INTERVAL);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_lock_and_brief_gui_handoffs_do_not_double_count() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("lane-background-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let mut recorder = Recorder::default();
        let never = || panic!("should not sample");
        recorder.tick(&dir, never)?;
        let lock = File::create(dir.join("usage.lock"))?;
        let mut db = Connection::open(dir.join("usage.sqlite3"))?;
        Ledger::load(&db, today())?;
        save(&mut db, Change::Settings(true, 30))?;
        recorder.tick(&dir, never)?;
        save(&mut db, Change::Background(true))?;
        let sample = |n| {
            Ok(vec![Interface {
                name: "wifi".into(),
                index: Some(2),
                counters: Some([n, n]),
                ..Default::default()
            }])
        };
        recorder.tick(&dir, || sample(10))?;
        recorder.tick(&dir, || sample(20))?;
        db.execute("UPDATE collection SET epoch=epoch+1", [])?;
        recorder.tick(&dir, || sample(80))?;
        recorder.tick(&dir, || sample(85))?;
        lock.try_lock()?;
        recorder.tick(&dir, never)?;
        lock.unlock()?;
        recorder.tick(&dir, || sample(110))?;
        save(&mut db, Change::Settings(false, 30))?;
        recorder.tick(&dir, never)?;
        assert_eq!(Ledger::load(&db, today())?.used("wifi", today()), 30);
        drop(db);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
