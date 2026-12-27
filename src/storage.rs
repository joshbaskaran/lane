use crate::{
    demo::{APPS, Breakdown, NETWORKS, Policy, Traffic},
    ui::networks::Profile,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::BTreeMap, env, path::PathBuf, sync::mpsc, thread, time::SystemTime};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub type Days = BTreeMap<i64, Breakdown>;

pub fn data_dir() -> Option<PathBuf> {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|base| base.join("lane"))
}

pub fn today() -> i64 {
    (SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400) as i64
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    pub compact: bool,
    pub hide_rates: bool,
    pub profiles: [Profile; 3],
    pub rules: [Option<usize>; 5],
    pub policies: [Policy; 5],
    pub record: bool,
    pub retention: i64,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            compact: false,
            hide_rates: false,
            profiles: std::array::from_fn(Profile::new),
            rules: crate::demo::DEFAULT_RULES,
            policies: Default::default(),
            record: true,
            retention: 30,
        }
    }
}
impl Preferences {
    fn validate(&self) -> Result<()> {
        if !Profile::valid(&self.profiles) || ![7,30,90].contains(&self.retention)
            || self.rules.iter().flatten().any(|&n|n>=NETWORKS.len())
            || self.policies.iter().enumerate().any(|(a,p)|matches!(p,Policy::Backup(n) if *n>=NETWORKS.len() || self.rules[a]==Some(*n))){
            return Err("Invalid saved Lane settings".into());
        }
        Ok(())
    }
}

enum Write {
    Settings(Box<Preferences>),
    Sample(i64, Box<Breakdown>),
    Clear,
    Prune,
}

fn load(db: &Connection, day: i64) -> Result<(Preferences, Days)> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY, prefs TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS daily(day INTEGER, app INTEGER, network INTEGER, down INTEGER NOT NULL, up INTEGER NOT NULL, PRIMARY KEY(day,app,network));")?;
    let raw: Option<String> = db
        .query_row("SELECT prefs FROM settings WHERE id=1", [], |r| r.get(0))
        .optional()?;
    let prefs: Preferences = raw
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default();
    prefs.validate()?;
    db.execute(
        "DELETE FROM daily WHERE day < ?",
        [day + 1 - prefs.retention],
    )?;
    let mut days = Days::new();
    let mut query = db.prepare("SELECT day,app,network,down,up FROM daily")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let a = usize::try_from(row.get::<_, i64>(1)?)?;
        let n = usize::try_from(row.get::<_, i64>(2)?)?;
        if a >= APPS.len() || n >= NETWORKS.len() {
            return Err("Unknown saved traffic key".into());
        }
        days.entry(row.get(0)?).or_default()[a][n] = Traffic {
            down: u64::try_from(row.get::<_, i64>(3)?)?,
            up: u64::try_from(row.get::<_, i64>(4)?)?,
        };
    }
    Ok((prefs, days))
}

fn write(db: &mut Connection, change: Write, day: i64, retention: &mut i64) -> Result<()> {
    let tx = db.transaction()?;
    let mut keep = *retention;
    match change {
        Write::Settings(p) => {
            p.validate()?;
            tx.execute(
                "INSERT OR REPLACE INTO settings VALUES (1,?)",
                [serde_json::to_string(&p)?],
            )?;
            keep = p.retention;
        }
        Write::Prune => {}
        Write::Clear => {
            tx.execute("DELETE FROM daily", [])?;
        }
        Write::Sample(date, data) => {
            let mut insert=tx.prepare_cached("INSERT INTO daily VALUES(?,?,?,?,?) ON CONFLICT(day,app,network) DO UPDATE SET down=down+excluded.down,up=up+excluded.up")?;
            for (a, row) in data.iter().enumerate() {
                for (n, t) in row.iter().enumerate() {
                    if *t != Traffic::default() {
                        insert.execute(params![
                            date,
                            a as i64,
                            n as i64,
                            i64::try_from(t.down)?,
                            i64::try_from(t.up)?
                        ])?;
                    }
                }
            }
        }
    }
    tx.execute("DELETE FROM daily WHERE day < ?", [day + 1 - keep])?;
    tx.commit()?;
    *retention = keep;
    Ok(())
}

pub struct Store {
    pub prefs: Preferences,
    pub days: Days,
    pub error: Option<String>,
    sender: Option<mpsc::Sender<Write>>,
    errors: mpsc::Receiver<String>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Store {
    pub fn open() -> Self {
        let dir = data_dir();
        Self::open_dir(dir)
    }
    fn open_dir(dir: Option<PathBuf>) -> Self {
        let (sender, commands) = mpsc::channel();
        let (fail, errors) = mpsc::channel();
        let mut store = Self {
            sender: None,
            errors,
            worker: None,
            error: None,
            days: Days::new(),
            prefs: Preferences::default(),
        };
        let start = || -> Result<(Connection, Preferences, Days)> {
            let dir = dir.ok_or("No user data directory")?;
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)?;
            let db = Connection::open(dir.join("demo.sqlite3"))?;
            let (prefs, days) = load(&db, today())?;
            Ok((db, prefs, days))
        };
        match start() {
            Ok((mut db, prefs, days)) => {
                let mut retention = prefs.retention;
                store.prefs = prefs;
                store.days = days;
                store.sender = Some(sender);
                store.worker = Some(thread::spawn(move || {
                    for change in commands {
                        if let Err(e) = write(&mut db, change, today(), &mut retention) {
                            eprintln!("Lane storage: {e}");
                            let _ = fail.send(e.to_string());
                            break;
                        }
                    }
                }));
            }
            Err(e) => {
                eprintln!("Lane storage: {e}");
                store.error = Some(e.to_string());
            }
        }
        store
    }

    fn send(&mut self, change: Write) {
        if let Some(tx) = &self.sender
            && tx.send(change).is_err()
        {
            self.error
                .get_or_insert_with(|| "Storage worker stopped".into());
        }
    }
    pub fn save(&mut self, prefs: Preferences) {
        if prefs != self.prefs {
            self.days
                .retain(|day, _| *day >= today() + 1 - prefs.retention);
            self.send(Write::Settings(Box::new(prefs.clone())));
            self.prefs = prefs;
        }
    }
    pub fn tick(&mut self, sample: Breakdown) {
        if let Ok(error) = self.errors.try_recv() {
            self.error = Some(error);
        }
        let day = today();
        let previous = self.days.len();
        self.days
            .retain(|d, _| *d >= day + 1 - self.prefs.retention);
        if !self.prefs.record && self.days.len() != previous {
            self.send(Write::Prune);
        }
        if self.prefs.record {
            add(self.days.entry(day).or_default(), &sample);
            self.send(Write::Sample(day, Box::new(sample)));
        }
    }
    pub fn clear(&mut self) {
        self.days.clear();
        self.send(Write::Clear);
    }
    pub fn usage(&self, count: i64) -> Breakdown {
        let mut total = Breakdown::default();
        let day = today();
        for (_, data) in self.days.range(day + 1 - count..=day) {
            add(&mut total, data);
        }
        total
    }
}
fn add(total: &mut Breakdown, data: &Breakdown) {
    for (row, source) in total.iter_mut().zip(data) {
        for (value, amount) in row.iter_mut().zip(source) {
            *value += *amount;
        }
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopen_preserves_settings_and_counts_only_saved_samples() -> Result<()> {
        let path = env::temp_dir().join(format!(
            "lane-test-{}-{}.sqlite",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
        ));
        let mut db = Connection::open(&path)?;
        let (mut prefs, _) = load(&db, 100)?;
        prefs.profiles[0].name = "Office".into();
        prefs.compact = true;
        prefs.hide_rates = true;
        prefs.rules[0] = Some(0);
        prefs.policies[0] = Policy::Backup(2);
        prefs.retention = 7;
        let mut keep = 30;
        write(
            &mut db,
            Write::Settings(Box::new(prefs.clone())),
            100,
            &mut keep,
        )?;
        let mut data = Breakdown::default();
        data[0][0] = Traffic { down: 11, up: 3 };
        for day in [100, 101, 101] {
            write(&mut db, Write::Sample(day, Box::new(data)), day, &mut keep)?;
        }
        drop(db);
        let mut db = Connection::open(&path)?;
        let (restored, days) = load(&db, 107)?;
        assert_eq!(restored, prefs);
        assert_eq!(days.len(), 1);
        assert_eq!(days[&101][0][0], Traffic { down: 22, up: 6 });
        write(&mut db, Write::Clear, 107, &mut keep)?;
        assert_eq!(load(&db, 107)?, (prefs, Days::new()));
        drop(db);
        std::fs::remove_file(path)?;
        Ok(())
    }
    #[test]
    fn worker_flushes_on_close_and_honors_pause_across_sessions() -> Result<()> {
        let dir = env::temp_dir().join(format!(
            "lane-worker-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
        ));
        let open = || Store::open_dir(Some(dir.clone()));
        let mut store = open();
        assert!(store.error.is_none());
        let mut sample = Breakdown::default();
        sample[3][2] = Traffic { down: 43, up: 2 };
        store.tick(sample);
        store.save(Preferences {
            record: false,
            ..Default::default()
        });
        store.tick(sample);
        drop(store);
        let mut store = open();
        assert!(!store.prefs.record);
        store.tick(sample);
        assert_eq!(store.usage(7), sample);
        store.clear();
        drop(store);
        let store = open();
        assert!(store.error.is_none());
        assert!(store.days.is_empty());
        assert!(!store.prefs.record);
        drop(store);
        std::fs::remove_file(dir.join("demo.sqlite3"))?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn malformed_route_is_rejected_before_indexing() {
        let mut p = Preferences::default();
        p.rules[0] = Some(NETWORKS.len());
        assert!(p.validate().is_err());
    }
}
