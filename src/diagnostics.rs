//! A separate, opt-in rolling journal. Reports are built from typed events,
//! never from command lines, process output, inventory or free-form errors.
use crate::storage::{
    data_dir,
    private::{self, Access},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FILE: &str = "diagnostics.sqlite3";
const LIMIT: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Starting,
    StrictRequested,
    BackupRequested,
    FallbackRequested,
    Primary,
    Backup,
    Blocked,
    Restored,
    DnsUnavailable,
    ForwarderFailed,
    LaunchFailed,
    Exited,
    AppFailed,
    StopRequested,
    LabPassed,
    LabFailed,
    ServiceOnline,
    DirectDiscovery,
    DiscoveryStopped,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::StrictRequested => "Strict launch requested",
            Self::BackupRequested => "Named backup authorized",
            Self::FallbackRequested => "Startup fallback authorized",
            Self::Starting => "Preparing launch",
            Self::Primary => "Primary attached",
            Self::Backup => "Backup attached",
            Self::Blocked => "Link changed or lost · blocked",
            Self::Restored => "Primary restored",
            Self::DnsUnavailable => "Link DNS unavailable or incompatible",
            Self::ForwarderFailed => "Forwarder unavailable",
            Self::LaunchFailed => "Launch failed",
            Self::Exited => "Application exited",
            Self::AppFailed => "Application or guest exited with an error",
            Self::StopRequested => "Stop requested",
            Self::LabPassed => "Isolated checks passed",
            Self::LabFailed => "Isolated checks failed",
            Self::ServiceOnline => "User service connected",
            Self::DirectDiscovery => "Direct discovery",
            Self::DiscoveryStopped => "Discovery stopped",
        }
    }
}

pub struct Event {
    pub time: u64,
    pub kind: Kind,
    pub app: String,
    pub link: String,
}
#[derive(Default)]
pub struct Snapshot {
    pub enabled: bool,
    pub events: Vec<Event>,
}
#[derive(Clone, Copy)]
pub enum Action {
    Enable,
    Disable,
    Clear,
}

fn directory() -> Result<PathBuf> {
    Ok(data_dir().ok_or("Missing user data directory")?)
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn open(dir: &Path, access: Access) -> Result<Connection> {
    let db = private::database(dir, FILE, access)?;
    db.busy_timeout(Duration::from_millis(75))?;
    Ok(db)
}
fn configure(dir: &Path, action: Action) -> Result<()> {
    let mut db = open(dir, Access::Create)?;
    let tx = db.transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS config(id INTEGER PRIMARY KEY,enabled INTEGER NOT NULL);
        INSERT OR IGNORE INTO config VALUES(1,0);
        CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY,stamp INTEGER, kind TEXT, app TEXT, link TEXT);
        CREATE TRIGGER IF NOT EXISTS rotate AFTER INSERT ON events BEGIN
        DELETE FROM events WHERE id <= NEW.id - 500; END;")?;
    match action {
        Action::Clear => {
            tx.execute("DELETE FROM events", [])?;
        }
        _ => {
            tx.execute(
                "UPDATE config SET enabled=? WHERE id=1",
                [matches!(action, Action::Enable)],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn change(action: Action) -> Result<()> {
    configure(&directory()?, action)
}
fn insert(db: &Connection, kind: Kind, app: &str, link: &str) -> Result<()> {
    db.execute("INSERT INTO events(stamp,kind,app,link) SELECT ?,?,?,? WHERE (SELECT enabled FROM config WHERE id=1)",
        params![now() as i64,serde_json::to_string(&kind)?,app,link])?;
    Ok(())
}

pub fn record(kind: Kind, program: Option<&Path>, link: Option<&str>) {
    // Logging is best effort. A busy log must not fail a launch.
    let Some(dir) = data_dir() else { return };
    if !dir.join(FILE).is_file() {
        return;
    }
    let Ok(db) = open(&dir, Access::Existing) else {
        return;
    };
    let app = program
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let _ = insert(&db, kind, app, link.unwrap_or(""));
}

fn read(dir: &Path) -> Result<Snapshot> {
    if !dir.join(FILE).try_exists()? {
        return Ok(Snapshot::default());
    }
    let db = open(dir, Access::ReadOnly)?;
    let enabled = db.query_row("SELECT enabled FROM config WHERE id=1", [], |r| r.get(0))?;
    let mut q = db.prepare("SELECT stamp,kind,app,link FROM events ORDER BY id DESC LIMIT ?")?;
    let mut rows = q.query([LIMIT as i64])?;
    let mut events = vec![];
    while let Some(r) = rows.next()? {
        events.push(Event {
            time: r.get::<_, i64>(0)?.try_into()?,
            kind: serde_json::from_str(&r.get::<_, String>(1)?)?,
            app: r.get(2)?,
            link: r.get(3)?,
        });
    }
    Ok(Snapshot { enabled, events })
}
pub fn snapshot() -> Result<Snapshot> {
    read(&directory()?)
}

fn alias<'a>(map: &mut BTreeMap<&'a str, usize>, name: &'a str) -> Option<usize> {
    let id = map.len() + 1;
    (!name.is_empty()).then(|| *map.entry(name).or_insert(id))
}

impl Snapshot {
    pub fn report(&self) -> serde_json::Value {
        let mut apps = BTreeMap::new();
        let mut links = BTreeMap::new();
        let start = self.events.last().map_or(0, |e| e.time);
        let events = self
            .events
            .iter()
            .rev()
            .map(|e| {
                serde_json::json!({
                    "after_seconds":e.time.saturating_sub(start),"event":e.kind,
                    "app":alias(&mut apps,&e.app),"link":alias(&mut links,&e.link)
                })
            })
            .collect::<Vec<_>>();
        serde_json::json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"architecture":std::env::consts::ARCH,
            "checks":crate::setup::checks().iter().map(|c|(c.name.trim_start_matches("/usr/bin/"),c.available)).collect::<BTreeMap<_,_>>(),
            "events":events})
    }
    pub fn export(&self) -> Result<PathBuf> {
        let dir = directory()?;
        private::directory(&dir, true)?;
        let path = dir.join(format!("lane-report-{}.json", now()));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&serde_json::to_vec_pretty(&self.report())?)?;
        file.sync_all()?;
        Ok(path)
    }
}

pub fn cli(option: Option<&str>) -> Result<()> {
    match option {
        Some("on") => change(Action::Enable)?,
        Some("off") => change(Action::Disable)?,
        Some("clear") => change(Action::Clear)?,
        _ => {}
    }
    let state = snapshot()?;
    let mut out = io::stdout().lock();
    if option == Some("--json") {
        serde_json::to_writer_pretty(&mut out, &state.report())?;
        writeln!(out)?;
    } else {
        writeln!(
            out,
            "Diagnostics {} · {} events",
            if state.enabled { "on" } else { "off" },
            state.events.len()
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_rotation_redaction_and_clear() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("lane-events-{}-{}", std::process::id(), now()));
        assert!(!read(&dir)?.enabled && !dir.exists());
        configure(&dir, Action::Disable)?;
        let mut db = open(&dir, Access::Existing)?;
        insert(&db, Kind::Starting, "hidden", "wifi")?;
        assert!(read(&dir)?.events.is_empty());
        configure(&dir, Action::Enable)?;
        let tx = db.transaction()?;
        for i in 0..LIMIT + 2 {
            insert(
                &tx,
                if i < 2 { Kind::Starting } else { Kind::Backup },
                "secret-app",
                "private-link",
            )?;
        }
        tx.commit()?;
        configure(&dir, Action::Disable)?;
        insert(&db, Kind::Exited, "private", "net")?;
        let s = read(&dir)?;
        assert_eq!(s.events.len(), LIMIT);
        assert!(s.events.iter().all(|e| e.kind == Kind::Backup));
        let report = s.report();
        assert_eq!(report["events"][0]["app"], 1);
        assert_eq!(report["events"][1]["link"], 1);
        assert_eq!(report["events"][0]["after_seconds"], 0);
        let json = report.to_string();
        for secret in ["secret-app", "private-link", &s.events[0].time.to_string()] {
            assert!(!json.contains(secret));
        }
        configure(&dir, Action::Clear)?;
        assert!(read(&dir)?.events.is_empty());
        drop(db);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
