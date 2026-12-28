//! Only launch intent is durable. Never restore a confirmation or a live session.
use super::*;
use crate::storage::{
    data_dir,
    private::{Access, database},
};
use rusqlite::OptionalExtension;
use std::path::Path;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FILE: &str = "networks.sqlite3";
type Saved = (Option<Target>, Vec<(Identity, Plan)>);

#[derive(serde::Serialize)]
pub(crate) struct Preview {
    pub name: String,
    pub identity: Identity,
    pub pids: Vec<u32>,
    pub source: &'static str,
    pub ipv4: Outcome,
    pub ipv6: Outcome,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Selected(Target),
    Blocked,
    Unknown,
    Unassigned,
}

impl Preview {
    pub(crate) fn session_choice(&self) -> io::Result<[u64; 3]> {
        let index = |outcome: &Outcome| match outcome {
            Outcome::Selected(target) => target.index.map(u64::from),
            Outcome::Blocked | Outcome::Unassigned => Some(0),
            Outcome::Unknown => None,
        };
        let mode = match self.source {
            "override" => 2,
            "default" => 1,
            "none" => 0,
            _ => return Err(io::Error::other("Unexpected assignment source")),
        };
        let unresolved =
            || io::Error::other("Unresolved network choice. Review lane policy first.");
        Ok([
            mode,
            index(&self.ipv4).ok_or_else(unresolved)?,
            index(&self.ipv6).ok_or_else(unresolved)?,
        ])
    }
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Selected(target) => write!(f, "{}", target.name.escape_debug()),
            Self::Blocked => f.write_str("blocked"),
            Self::Unknown => f.write_str("unknown"),
            Self::Unassigned => f.write_str("unassigned"),
        }
    }
}

#[derive(serde::Serialize)]
pub(crate) struct PolicyPreview {
    pub revision: i64,
    pub applications: Vec<Preview>,
}

impl Plans {
    pub(crate) fn saved_preview() -> io::Result<PolicyPreview> {
        let mut plans = Self::default();
        let dir = data_dir().ok_or_else(|| io::Error::other("Missing user data directory"))?;
        plans
            .restore(&dir)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let links = crate::discovery::networks::discover()?;
        let applications = crate::discovery::applications::Catalog::load()
            .running()?
            .into_iter()
            .filter(|app| !app.pids.is_empty())
            .map(|app| plans.describe(app, &links))
            .collect();
        Ok(PolicyPreview {
            revision: plans.revision,
            applications,
        })
    }

    fn describe(&self, app: Application, links: &[Interface]) -> Preview {
        let plan = self.effective(&app.identity, &app.name);
        let source = if self.overridden(&app.identity) {
            "override"
        } else if plan.is_some() {
            "default"
        } else {
            "none"
        };
        let resolve = |v6| {
            let Some(plan) = &plan else {
                return Outcome::Unassigned;
            };
            match plan.resolve(links.iter(), v6) {
                Some(Decision::Route(target)) if target.index.is_some() => {
                    Outcome::Selected(target)
                }
                Some(Decision::Block) => Outcome::Blocked,
                _ => Outcome::Unknown,
            }
        };
        Preview {
            name: app.name,
            identity: app.identity,
            pids: app.pids,
            source,
            ipv4: resolve(false),
            ipv6: resolve(true),
        }
    }
}

impl Plans {
    pub(crate) fn load() -> Self {
        let mut plans = Self::default();
        if data_dir().is_none_or(|dir| plans.restore(&dir).is_err()) {
            plans.save_error = true;
        }
        plans
    }

    fn restore(&mut self, dir: &Path) -> Result<()> {
        if !dir.join(FILE).try_exists()? {
            return Ok(());
        }
        let db = database(dir, FILE, Access::ReadOnly)?;
        let row = db
            .query_row(
                "SELECT revision, body FROM preferences WHERE id=1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        if let Some((revision, body)) = row {
            let (default, overrides): Saved = serde_json::from_slice(&body)?;
            let count = overrides.len();
            let drafts: BTreeMap<_, _> = overrides.into_iter().collect();
            if revision <= 0 || drafts.len() != count {
                return Err("Invalid or duplicate saved preferences".into());
            }
            self.revision = revision;
            self.default_link = default;
            self.drafts = drafts;
        }
        Ok(())
    }

    fn persist(&mut self, dir: &Path) -> Result<()> {
        let body =
            serde_json::to_vec(&(&self.default_link, self.drafts.iter().collect::<Vec<_>>()))?;
        let db = database(dir, FILE, Access::Create)?;
        db.busy_timeout(std::time::Duration::from_millis(50))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS preferences(id INTEGER PRIMARY KEY,revision INTEGER NOT NULL,body BLOB NOT NULL)")?;
        // A second window must not replace settings saved since it opened.
        let changed = if self.revision == 0 {
            db.execute("INSERT OR IGNORE INTO preferences VALUES(1,1,?1)", [body])?
        } else {
            db.execute(
                "UPDATE preferences SET revision=revision+1,body=?1 WHERE id=1 AND revision=?2",
                rusqlite::params![body, self.revision],
            )?
        };
        if changed != 1 {
            return Err("Preference revision changed".into());
        }
        self.revision += 1;
        Ok(())
    }

    pub(super) fn save(&mut self) {
        self.save_error = data_dir().is_none_or(|dir| self.persist(&dir).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::{Identity, Plans, Result, Target};
    #[test]
    fn private_preferences_restore_overrides_without_approvals() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "lane-preferences-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let mut state = Plans::default();
        let key = Identity::Executable("/usr/bin/browser".into());
        state.set_default(Some(Target {
            name: "wifi".into(),
            index: Some(6),
        }));
        state.assign(
            key.clone(),
            "Browser".into(),
            Target {
                name: "wired".into(),
                index: Some(4),
            },
        );
        state.review = Some((key.clone(), state.drafts[&key].clone()));
        state.persist(&dir)?;
        let mut other = Plans::default();
        other.restore(&dir)?;
        assert!(other.review.is_none() && other.sessions.is_empty());
        assert_eq!(other.default_link, state.default_link);
        assert!(other.drafts == state.drafts);
        state.set_default(None);
        state.persist(&dir)?;
        assert!(other.persist(&dir).is_err());
        other.restore(&dir)?;
        assert!(other.default_link.is_none());
        assert_eq!(other.primary(&key), Some("wired"));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
