//! Local, read-only Linux inventory. No network requests or process arguments.
pub mod applications;
pub mod networks;

use applications::{Application, Catalog};
use networks::Interface;
use std::time::{Duration, Instant};

pub const INTERVAL: Duration = Duration::from_secs(3);

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    pub elapsed: Duration,
    pub links: Result<Vec<Interface>, String>,
    pub apps: Result<Vec<Application>, String>,
}

pub struct Scanner {
    started: Instant,
    catalog: Catalog,
    loaded: Option<Instant>,
}
impl Default for Scanner {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            catalog: Catalog::default(),
            loaded: None,
        }
    }
}
impl Scanner {
    pub fn sample(&mut self) -> Snapshot {
        let links = networks::discover().map_err(|e| e.to_string());
        let elapsed = self.started.elapsed();
        if self
            .loaded
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            self.catalog = Catalog::load();
            self.loaded = Some(Instant::now());
        }
        let apps = self.catalog.running().map_err(|e| e.to_string());
        Snapshot {
            elapsed,
            links,
            apps,
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn local_inventory_contains_the_current_process_and_loopback() -> std::io::Result<()> {
        let apps = super::applications::Catalog::load().running()?;
        assert!(apps.iter().any(|a| a.pids.contains(&std::process::id())));
        let interfaces = super::networks::discover()?;
        assert!(interfaces.iter().any(|n| n.kind == "Loopback"));
        Ok(())
    }
}
