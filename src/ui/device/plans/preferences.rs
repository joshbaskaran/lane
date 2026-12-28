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
            self.revision = revision;
            self.default_link = default;
            self.drafts = overrides.into_iter().collect();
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
