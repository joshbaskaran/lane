//! Real counters have a separate database and consent from the simulation.
pub mod background;
mod external;
use crate::storage::{
    data_dir,
    private::{self, Access},
    today,
};
use rusqlite::{Connection, params};
use std::{cell::RefCell, rc::Rc};
use std::{collections::BTreeMap, fs::File, sync::mpsc, thread};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub link: String,
    pub kind: String,
    // Empty for device counters. Never infer an app from a shared interface.
    pub app: String,
}

pub struct Reading {
    pub key: Key,
    pub generation: u64,
    pub bytes: [u64; 2],
}

type Rows = BTreeMap<(i64, Key), [u64; 2]>;
#[derive(Default)]
struct Ledger {
    days: Rows,
    limits: BTreeMap<String, i64>,
    previous: BTreeMap<Key, (u64, [u64; 2])>,
    enabled: bool,
    background: bool,
    outside: bool,
    tcp: external::Sampler,
    keep: i64,
}

enum Change {
    Settings(bool, i64),
    Background(bool),
    Outside(bool),
    Limit(String, i64),
    Clear,
    Sample(i64, Rows),
}

impl Ledger {
    fn used(&self, link: &str, day: i64) -> u64 {
        self.days
            .range(
                (
                    day,
                    Key {
                        link: link.into(),
                        ..Default::default()
                    },
                )..,
            )
            .take_while(|((d, k), _)| *d == day && k.link == link)
            .filter(|((_, k), _)| k.app.is_empty())
            .fold(0u64, |sum, (_, b)| {
                sum.saturating_add(b[0]).saturating_add(b[1])
            })
    }
    fn load(db: &Connection, day: i64) -> Result<Self> {
        db.execute_batch("CREATE TABLE IF NOT EXISTS preferences(id INTEGER PRIMARY KEY, enabled INTEGER, keep INTEGER);
        INSERT OR IGNORE INTO preferences VALUES(1,0,30);
        CREATE TABLE IF NOT EXISTS outside_apps(id INTEGER PRIMARY KEY, enabled INTEGER NOT NULL);
        INSERT OR IGNORE INTO outside_apps VALUES(1,0);
        CREATE TABLE IF NOT EXISTS collection(id INTEGER PRIMARY KEY, background INTEGER NOT NULL, epoch INTEGER NOT NULL);
        INSERT OR IGNORE INTO collection VALUES(1,0,0);
        CREATE TABLE IF NOT EXISTS limits(link TEXT PRIMARY KEY, mb INTEGER CHECK(mb>0));
        CREATE TABLE IF NOT EXISTS usage(day INTEGER, link TEXT, kind TEXT, app TEXT, rx INTEGER, tx INTEGER, PRIMARY KEY(day,link,kind,app));")?;
        let (enabled, keep) =
            db.query_row("SELECT enabled,keep FROM preferences WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?))
            })?;
        if ![7, 30, 90].contains(&keep) {
            return Err("Invalid history retention".into());
        }
        db.execute("DELETE FROM usage WHERE day < ?", [day + 1 - keep])?;
        let mut query = db.prepare("SELECT day,link,kind,app,rx,tx FROM usage")?;
        let days = query
            .query_map([], |r| {
                Ok((
                    (
                        r.get(0)?,
                        Key {
                            link: r.get(1)?,
                            kind: r.get(2)?,
                            app: r.get(3)?,
                        },
                    ),
                    [
                        r.get::<_, i64>(4)?
                            .try_into()
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        r.get::<_, i64>(5)?
                            .try_into()
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    ],
                ))
            })?
            .collect::<rusqlite::Result<Rows>>()?;
        let limits = db
            .prepare("SELECT link,mb FROM limits")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let background = db.query_row("SELECT background FROM collection WHERE id=1", [], |r| {
            r.get(0)
        })?;
        let outside = db.query_row("SELECT enabled FROM outside_apps WHERE id=1", [], |r| {
            r.get(0)
        })?;
        Ok(Self {
            outside,
            background,
            limits,
            days,
            enabled,
            keep,
            ..Default::default()
        })
    }

    fn sample(&mut self, day: i64, readings: Vec<Reading>) -> Option<Change> {
        let before = self.days.len();
        while self
            .days
            .first_key_value()
            .is_some_and(|((d, _), _)| *d <= day - self.keep)
        {
            self.days.pop_first();
        }
        let mut changed = Rows::new();
        let old = std::mem::take(&mut self.previous);
        if self.enabled {
            if self.outside {
                for (app, bytes) in self.tcp.poll() {
                    let row = (
                        day,
                        Key {
                            link: "Network unknown".into(),
                            kind: "TCP".into(),
                            app,
                        },
                    );
                    let total = self.days.entry(row.clone()).or_default();
                    for i in 0..2 {
                        total[i] = total[i].saturating_add(bytes[i]);
                    }
                    changed.insert(row, *total);
                }
            }
            for Reading {
                key,
                generation,
                bytes,
            } in readings
            {
                self.previous.insert(key.clone(), (generation, bytes));
                let Some(&(id, last)) = old.get(&key) else {
                    continue;
                };
                if id != generation || bytes == last || bytes[0] < last[0] || bytes[1] < last[1] {
                    continue;
                }
                let row = (day, key);
                let total = self.days.entry(row.clone()).or_default();
                for i in 0..2 {
                    total[i] = total[i].saturating_add(bytes[i] - last[i]);
                }
                changed.insert(row, *total);
            }
        }
        (before != self.days.len() || !changed.is_empty()).then_some(Change::Sample(day, changed))
    }
}

fn save(db: &mut Connection, change: Change) -> Result<()> {
    let tx = db.transaction()?;
    let mut day = today();
    match change {
        Change::Outside(enabled) => {
            tx.execute("UPDATE outside_apps SET enabled=? WHERE id=1", [enabled])?;
        }
        Change::Background(enabled) => {
            tx.execute("UPDATE collection SET background=? WHERE id=1", [enabled])?;
        }
        Change::Settings(enabled, keep) => {
            tx.execute(
                "UPDATE preferences SET enabled=?,keep=? WHERE id=1",
                params![enabled, keep],
            )?;
        }
        Change::Limit(link, mb) => {
            if mb == 0 {
                tx.execute("DELETE FROM limits WHERE link=?", [link])?;
            } else {
                tx.execute(
                    "INSERT OR REPLACE INTO limits VALUES(?,?)",
                    params![link, mb],
                )?;
            }
        }
        Change::Clear => {
            tx.execute("DELETE FROM limits", [])?;
            tx.execute("DELETE FROM usage", [])?;
        }
        Change::Sample(date, rows) => {
            day = date;
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO usage VALUES(?,?,?,?,?,?)")?;
            for ((d, key), [rx, tx]) in rows {
                put.execute(params![
                    d,
                    key.link,
                    key.kind,
                    key.app,
                    i64::try_from(rx)?,
                    i64::try_from(tx)?
                ])?;
            }
        }
    }
    tx.execute(
        "DELETE FROM usage WHERE day <= ? - (SELECT keep FROM preferences WHERE id=1)",
        [day],
    )?;
    tx.commit()?;
    Ok(())
}

type Totals = BTreeMap<Key, [u64; 2]>;
#[derive(Default)]
struct Summary {
    day: i64,
    period: i64,
    totals: Rc<Totals>,
}
pub struct History {
    summary: RefCell<Option<Summary>>,
    ledger: Ledger,
    pub error: Option<String>,
    sender: Option<mpsc::Sender<Change>>,
    failures: mpsc::Receiver<String>,
    worker: Option<thread::JoinHandle<()>>,
}

fn open() -> Result<(File, Connection, Ledger)> {
    let dir = data_dir().ok_or("Missing user data directory")?;
    let lock = private::lock(&dir, true)?;
    // Background ticks only hold the lock for one short transaction.
    for _ in 0..20 {
        if lock.try_lock().is_ok() {
            let db = private::database(&dir, "usage.sqlite3", Access::Create)?;
            let ledger = Ledger::load(&db, today())?;
            db.execute("UPDATE collection SET epoch=epoch+1 WHERE id=1", [])?;
            return Ok((lock, db, ledger));
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    Err("Cannot lock history. Check for another open Lane window.".into())
}

impl History {
    pub fn open() -> Self {
        let (fail, failures) = mpsc::channel();
        let mut history = Self {
            summary: RefCell::default(),
            ledger: Ledger::default(),
            error: None,
            sender: None,
            failures,
            worker: None,
        };
        match open() {
            Err(e) => history.error = Some(e.to_string()),
            Ok((lock, mut db, ledger)) => {
                let (sender, commands) = mpsc::channel();
                history.ledger = ledger;
                history.sender = Some(sender);
                history.worker = Some(thread::spawn(move || {
                    let _lock = lock;
                    for change in commands {
                        if let Err(e) = save(&mut db, change) {
                            let _ = fail.send(e.to_string());
                            break;
                        }
                    }
                }));
            }
        }
        history
    }
    fn send(&mut self, change: Change) {
        if let Some(sender) = &self.sender
            && sender.send(change).is_err()
        {
            self.error = Some("History writer stopped".into());
        }
    }
    pub fn enabled(&self) -> bool {
        self.error.is_none() && self.ledger.enabled
    }
    pub fn outside(&self) -> bool {
        self.ledger.outside
    }
    pub fn tcp_failed(&self) -> bool {
        self.ledger.tcp.failed
    }
    pub fn set_outside(&mut self, enabled: bool) {
        self.ledger.tcp = external::Sampler::default();
        self.ledger.outside = enabled;
        self.send(Change::Outside(enabled));
    }
    pub fn background(&self) -> bool {
        self.ledger.background
    }
    pub fn set_background(&mut self, enabled: bool) {
        self.ledger.background = enabled;
        self.send(Change::Background(enabled));
    }
    pub fn keep(&self) -> i64 {
        self.ledger.keep
    }
    pub fn reset(&mut self) {
        self.summary.take();
        self.ledger.previous.clear();
        self.ledger.tcp = external::Sampler::default();
    }
    pub fn sample(&mut self, readings: Vec<Reading>) {
        if let Ok(message) = self.failures.try_recv() {
            self.error = Some(message);
        }
        if self.error.is_none()
            && let Some(change) = self.ledger.sample(today(), readings)
        {
            self.summary.take();
            self.send(change);
        }
    }
    pub fn settings(&mut self, enabled: bool, keep: i64) {
        if ![7, 30, 90].contains(&keep) {
            return;
        }
        self.reset();
        self.ledger.enabled = enabled;
        self.ledger.keep = keep;
        let first = today() + 1 - keep;
        self.ledger.days.retain(|(d, _), _| *d >= first);
        self.send(Change::Settings(enabled, keep));
    }
    pub fn clear(&mut self) {
        self.reset();
        self.ledger.days.clear();
        self.ledger.limits.clear();
        self.send(Change::Clear);
    }
    pub fn limit(&mut self, link: String, mb: i64) {
        if mb == 0 {
            self.ledger.limits.remove(&link);
        } else {
            self.ledger.limits.insert(link.clone(), mb);
        }
        self.send(Change::Limit(link, mb));
    }
    pub fn limits(&self) -> &BTreeMap<String, i64> {
        &self.ledger.limits
    }
    pub fn used(&self, link: &str) -> u64 {
        self.ledger.used(link, today())
    }
    pub fn warnings(&self) -> Vec<&str> {
        self.limits()
            .iter()
            .filter(|(name, mb)| self.used(name) >= (**mb as u64).saturating_mul(1_000_000))
            .map(|(name, _)| name.as_str())
            .collect()
    }
    pub fn totals(&self, period: i64) -> Rc<Totals> {
        let day = today();
        if let Some(summary) = self.summary.borrow().as_ref()
            && summary.day == day
            && summary.period == period
        {
            return summary.totals.clone();
        }
        let first = day + 1 - period;
        let mut totals = Totals::new();
        for ((_, key), bytes) in self
            .ledger
            .days
            .range((first, Key::default())..(day + 1, Key::default()))
        {
            if let Some(t) = totals.get_mut(key) {
                for i in 0..2 {
                    t[i] = t[i].saturating_add(bytes[i]);
                }
            } else {
                totals.insert(key.clone(), *bytes);
            }
        }
        let totals = Rc::new(totals);
        self.summary.replace(Some(Summary {
            day,
            period,
            totals: totals.clone(),
        }));
        totals
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(serde::Serialize)]
pub struct Recorded {
    pub network: String,
    pub source: String,
    pub application: String,
    pub down: i64,
    pub up: i64,
}

pub fn recorded_today() -> Result<Vec<Recorded>> {
    let dir = data_dir().ok_or("Missing user data directory")?;
    if !dir.join("usage.sqlite3").try_exists()? {
        return Ok(vec![]);
    }
    let db = private::database(&dir, "usage.sqlite3", Access::ReadOnly)?;
    recorded(&db, today())
}
fn recorded(db: &Connection, day: i64) -> Result<Vec<Recorded>> {
    let mut q =
        db.prepare("SELECT link,kind,app,rx,tx FROM usage WHERE day=? ORDER BY link,kind,app")?;
    Ok(q.query_map([day], |r| {
        Ok(Recorded {
            network: r.get(0)?,
            source: r.get(1)?,
            application: r.get(2)?,
            down: r.get(3)?,
            up: r.get(4)?,
        })
    })?
    .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(generation: u64, rx: u64, tx: u64) -> Vec<Reading> {
        vec![Reading {
            key: Key {
                link: "eth".into(),
                kind: "Ethernet".into(),
                app: String::new(),
            },
            generation,
            bytes: [rx, tx],
        }]
    }
    fn fixture(days: i64, apps: usize) -> History {
        let mut ledger = Ledger {
            keep: 90,
            ..Default::default()
        };
        let now = today();
        for day in now + 1 - days..=now {
            for id in 0..apps {
                let key = Key {
                    link: format!("net{}", id % 8),
                    kind: "TCP".into(),
                    app: format!("app{id}"),
                };
                ledger.days.insert((day, key), [1024, 512]);
            }
            for id in 0..8 {
                let link = format!("net{id}");
                ledger.limits.insert(link.clone(), 1);
                ledger.days.insert(
                    (
                        day,
                        Key {
                            link,
                            kind: "Ethernet".into(),
                            app: String::new(),
                        },
                    ),
                    [800000, 200000],
                );
            }
        }
        History {
            summary: RefCell::default(),
            ledger,
            error: None,
            sender: None,
            failures: mpsc::channel().1,
            worker: None,
        }
    }

    #[test]
    fn summary_follows_period_samples_and_deletion() {
        let mut h = fixture(90, 2);
        let key = read(1, 0, 0).remove(0).key;
        let a = h.totals(1);
        assert!(Rc::ptr_eq(&a, &h.totals(1)));
        assert_eq!(h.warnings().len(), 8);
        assert_eq!(h.totals(7).values().filter(|v| v[0] == 7168).count(), 2);
        h.settings(true, 7);
        assert_eq!(h.totals(90).values().filter(|v| v[0] == 7168).count(), 2);
        h.sample(read(1, 10, 20));
        let before = h.totals(1);
        h.sample(read(1, 21, 24));
        assert!(!before.contains_key(&key));
        assert_eq!(h.totals(1)[&key], [11, 4]);
        h.clear();
        assert!(h.totals(1).is_empty());
        assert!(h.warnings().is_empty());
    }

    #[test]
    #[ignore = "manual workload measurement"]
    fn history_workload() {
        let history = fixture(90, 500);
        for period in [1, 90] {
            let start = std::time::Instant::now();
            for _ in 0..20 {
                std::hint::black_box(history.warnings());
                std::hint::black_box(history.totals(period));
            }
            println!(
                "{period} days, 20 summaries with alerts: {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn only_consecutive_samples_of_the_same_device_count() {
        let mut l = Ledger {
            enabled: true,
            keep: 7,
            ..Default::default()
        };
        for readings in [
            read(1, 100, 30),
            read(1, 1, 60),
            read(2, 300, 100),
            vec![],
            read(2, 500, 200),
        ] {
            assert!(l.sample(10, readings).is_none());
        }
        l.sample(10, read(2, 523, 202));
        l.enabled = false;
        l.sample(10, read(2, 900, 650));
        l.enabled = true;
        l.sample(10, read(2, 1000, 800));
        assert_eq!(l.days.values().next(), Some(&[23, 2]));
    }
    #[test]
    fn sqlite_reopen_expiry_and_clear() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let day = today();
        let mut l = Ledger::load(&db, day)?;
        assert!(!l.enabled);
        assert!(!l.outside && !l.background);
        save(&mut db, Change::Outside(true))?;
        let opt_in = Ledger::load(&db, day)?;
        assert!(opt_in.outside && !opt_in.background && !opt_in.enabled);
        save(&mut db, Change::Outside(false))?;
        save(&mut db, Change::Settings(true, 30))?;
        l = Ledger::load(&db, day)?;
        l.sample(day - 7, read(1, 50, 20));
        save(&mut db, l.sample(day - 7, read(1, 70, 30)).unwrap())?;
        save(&mut db, l.sample(day, read(1, 100, 80)).unwrap())?;
        save(&mut db, l.sample(day, read(1, 110, 90)).unwrap())?;
        assert_eq!(Ledger::load(&db, day)?.days, l.days);
        let rows = recorded(&db, day)?;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].down, rows[0].up), (40, 60));
        save(&mut db, Change::Settings(false, 7))?;
        let l = Ledger::load(&db, day)?;
        assert!(!l.enabled);
        assert_eq!(l.days.values().copied().collect::<Vec<_>>(), vec![[40, 60]]);
        save(&mut db, Change::Limit("eth".into(), 100))?;
        let mut reopened = Ledger::load(&db, day)?;
        assert_eq!(reopened.limits["eth"], 100);
        let mut app = read(1, 0, 0).remove(0).key;
        app.app = "editor".into();
        reopened.days.insert((day, app), [100, 300]);
        assert_eq!(reopened.used("eth", day), 100);
        assert_eq!(reopened.used("eth", day + 1), 0);
        save(&mut db, Change::Clear)?;
        assert!(Ledger::load(&db, day)?.limits.is_empty());
        assert!(Ledger::load(&db, day)?.days.is_empty());
        Ok(())
    }
}
