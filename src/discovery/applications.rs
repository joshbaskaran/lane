mod runtime;
use nix::unistd::Uid;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Identity {
    Executable(#[serde(with = "path_bytes")] PathBuf),
    Steam(u32),
    Wine(#[serde(with = "path_bytes")] PathBuf),
    Flatpak(String),
    Desktop(String),
}
impl Identity {
    pub fn label(&self) -> String {
        match self {
            Self::Executable(p) => p.display().to_string(),
            Self::Wine(p) => format!("Wine · {}", p.display()),
            Self::Steam(id) => format!("Steam · App ID {id}"),
            Self::Flatpak(id) => format!("Flatpak · {id}"),
            Self::Desktop(id) => id.clone(),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Application {
    pub name: String,
    pub identity: Identity,
    pub pids: Vec<u32>,
    pub installed: bool,
}

#[derive(Default)]
pub struct Catalog {
    titles: BTreeMap<Identity, String>,
    desktop_ids: BTreeMap<String, Identity>,
}

fn desktop_entry(text: &str, id: &str, paths: &[PathBuf]) -> Option<(Identity, String)> {
    let mut fields = BTreeMap::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
            continue;
        }
        if active && let Some((k, v)) = line.split_once('=') {
            fields.insert(k, v);
        }
    }
    if fields.get("Type") != Some(&"Application")
        || ["NoDisplay", "Hidden"]
            .iter()
            .any(|key| fields.get(key) == Some(&"true"))
    {
        return None;
    }
    let name = fields.get("Name")?.trim();
    if name.is_empty() {
        return None;
    }
    let key = if let Some(app) = fields.get("X-Flatpak") {
        Identity::Flatpak(app.to_string())
    } else if fields.get("DBusActivatable") == Some(&"true") && !fields.contains_key("Exec") {
        Identity::Desktop(id.to_owned())
    } else {
        let exec = fields.get("Exec").copied().unwrap_or("").trim();
        if let Some(game) = runtime::steam_entry(exec) {
            return Some((game, name.to_owned()));
        }
        let binary = if let Some(rest) = exec.strip_prefix('"') {
            rest.split_once('"')?.0
        } else {
            exec.split_whitespace().next().unwrap_or("")
        };
        // A shared launcher is not a unique application identity.
        let file = Path::new(binary).file_name()?.to_str()?;
        let shared = matches!(
            file,
            "sh" | "bash"
                | "env"
                | "flatpak"
                | "snap"
                | "java"
                | "python"
                | "python3"
                | "wine"
                | "wine64"
                | "wine-preloader"
                | "wine64-preloader"
                | "steam"
                | "xdg-open"
                | "gio"
        );
        let executable = if shared {
            None
        } else if Path::new(binary).is_absolute() {
            Some(PathBuf::from(binary))
        } else {
            paths.iter().map(|p| p.join(binary)).find(|p| p.is_file())
        };
        match executable.and_then(|p| p.canonicalize().ok()) {
            Some(path) => Identity::Executable(path),
            None => Identity::Desktop(id.to_owned()),
        }
    };
    Some((key, name.to_owned()))
}

impl Catalog {
    pub fn load() -> Self {
        let mut dirs = Vec::new();
        if let Some(home) = env::var_os("HOME") {
            let local = PathBuf::from(home).join(".local/share");
            dirs.push(
                env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .unwrap_or_else(|| local.clone()),
            );
            dirs.push(local.join("flatpak/exports/share"));
        }
        dirs.extend(env::split_paths(
            &env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
        ));
        dirs.push("/var/lib/flatpak/exports/share".into());
        let paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect();
        let mut seen = BTreeSet::new();
        let mut catalog = Self::default();
        for root in dirs.into_iter().filter(|p| p.is_absolute()) {
            let Ok(entries) = fs::read_dir(root.join("applications")) else {
                continue;
            };
            let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            for path in files {
                let Some(id) = path.file_name().and_then(|v| v.to_str()) else {
                    continue;
                };
                if !id.ends_with(".desktop") || !seen.insert(id.to_string()) {
                    continue;
                }
                if path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() < 1024 * 1024)
                    && let Ok(text) = fs::read_to_string(&path)
                    && let Some((identity, name)) = desktop_entry(&text, id, &paths)
                {
                    catalog
                        .desktop_ids
                        .insert(id.trim_end_matches(".desktop").to_owned(), identity.clone());
                    catalog.titles.entry(identity).or_insert(name);
                }
            }
        }
        catalog
    }

    // Inventory can include per-user entries and service data. A real UI
    // launch also needs an independent, system-installed native entry.
    pub fn system_launcher(&self, key: &Identity, title: &str) -> bool {
        self.desktop_ids.iter().any(|(id, identity)| {
            if identity != key {
                return false;
            }
            let file = Path::new("/usr/share/applications").join(format!("{id}.desktop"));
            file.symlink_metadata().is_ok_and(|m| {
                m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.len() < 1024 * 1024
            }) && fs::read_to_string(file).ok().is_some_and(|text| {
                desktop_entry(&text, id, &[PathBuf::from("/usr/bin")])
                    .is_some_and(|(system, name)| &system == key && name == title)
            })
        })
    }

    // Resolve only explicit application scopes with a known desktop ID. Do not
    // group ordinary descendants of a terminal or launcher by parent PID.
    fn scope_identity(&self, cgroup: &str) -> Option<Identity> {
        if let Some(id) = flatpak_scope(cgroup) {
            return Some(Identity::Flatpak(id));
        }
        for part in cgroup.split('/').rev() {
            let part = part.trim();
            let Some(prefix) = part
                .strip_suffix(".scope")
                .and_then(|s| s.rsplit_once('-'))
                .or_else(|| part.strip_suffix(".service")?.rsplit_once('@'))
                .filter(|(_, instance)| !instance.is_empty())
                .map(|(name, _)| name)
            else {
                continue;
            };
            for launcher in ["app-gnome-", "app-KDE-", "app-"] {
                if let Some(id) = prefix.strip_prefix(launcher)
                    && let Some(key) = self.desktop_ids.get(&id.replace(r"\x2d", "-"))
                {
                    return Some(key.clone());
                }
            }
        }
        None
    }

    fn grouped(&self, exe: PathBuf, cgroup: &str) -> Identity {
        let executable = Identity::Executable(exe);
        match self.scope_identity(cgroup) {
            Some(id @ Identity::Flatpak(_)) => id,
            Some(id) if !self.titles.contains_key(&executable) => id,
            _ => executable,
        }
    }

    pub fn running(&self) -> io::Result<Vec<Application>> {
        let uid = Uid::current().as_raw();
        let mut groups = BTreeMap::new();
        for entry in fs::read_dir("/proc")?.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            if !entry.metadata().is_ok_and(|m| m.uid() == uid) {
                continue;
            }
            let dir = entry.path();
            let Ok(exe) = fs::read_link(dir.join("exe")) else {
                continue;
            };
            let cgroup = fs::read_to_string(dir.join("cgroup")).unwrap_or_default();
            let runtime = runtime::identify(&dir, &exe, &cgroup);
            if fs::read_link(dir.join("exe")).as_ref().ok() != Some(&exe) {
                continue;
            }
            let identity = runtime.unwrap_or_else(|| self.grouped(exe, &cgroup));
            groups.entry(identity).or_insert_with(Vec::new).push(pid);
        }
        Ok(self.merge(groups))
    }

    fn merge(&self, mut groups: BTreeMap<Identity, Vec<u32>>) -> Vec<Application> {
        for key in self.titles.keys() {
            groups.entry(key.clone()).or_default();
        }
        let mut apps: Vec<_> = groups
            .into_iter()
            .map(|(identity, mut pids)| {
                pids.sort_unstable();
                let title = self.titles.get(&identity);
                let name = title.cloned().unwrap_or_else(|| match &identity {
                    Identity::Steam(id) => format!("Steam game {id}"),
                    Identity::Wine(path) | Identity::Executable(path) => path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    Identity::Flatpak(id) | Identity::Desktop(id) => id.clone(),
                });
                Application {
                    name,
                    identity,
                    pids,
                    installed: title.is_some(),
                }
            })
            .collect();
        apps.sort_by_cached_key(|app| {
            (app.pids.is_empty(), !app.installed, app.name.to_lowercase())
        });
        apps
    }
}

fn flatpak_scope(cgroup: &str) -> Option<String> {
    cgroup.split('/').find_map(|part| {
        let scope = part
            .trim()
            .strip_prefix("app-flatpak-")?
            .strip_suffix(".scope")?;
        let (id, instance) = scope.rsplit_once('-')?;
        (id.contains('.') && !instance.is_empty()).then(|| id.replace("\\x2d", "-"))
    })
}

// Linux executable filenames need not be UTF-8. Preserve their exact identity on the wire.
mod path_bytes {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        path.as_os_str().as_bytes().serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        Ok(OsString::from_vec(Vec::<u8>::deserialize(deserializer)?).into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_desktop_actions_and_hidden_launchers() {
        let text = "[Desktop Entry]\nType=Application\nName=Mail\nExec=env X=1 mail\n[Desktop Action Write]\nName=Write";
        assert_eq!(
            desktop_entry(text, "mail.desktop", &[]),
            Some((Identity::Desktop("mail.desktop".into()), "Mail".into()))
        );
        assert!(
            desktop_entry(
                &text.replace("Type=", "Hidden=true\nType="),
                "mail.desktop",
                &[]
            )
            .is_none()
        );
        assert_eq!(
            flatpak_scope("0::/user.slice/app-flatpak-org.example.Mail-123.scope/sub"),
            Some("org.example.Mail".into())
        );
    }
    #[test]
    fn scopes_group_helpers_only_for_recognized_desktop_entries() {
        let mut catalog = Catalog::default();
        catalog
            .desktop_ids
            .insert("my-app".into(), Identity::Desktop("my-app.desktop".into()));
        assert_eq!(
            catalog.scope_identity(r"0::/app.slice/app-my-app-77.scope"),
            Some(Identity::Desktop("my-app.desktop".into()))
        );
        assert_eq!(
            catalog.scope_identity(r"0::/app.slice/app-my\x2dapp@abc.service/child"),
            Some(Identity::Desktop("my-app.desktop".into()))
        );
        let id = Identity::Desktop("org.example.Editor.desktop".into());
        catalog
            .desktop_ids
            .insert("org.example.Editor".into(), id.clone());
        assert_eq!(
            catalog.scope_identity("0::/app.slice/app-gnome-org.example.Editor-77.scope/helper"),
            Some(id)
        );
        assert_eq!(
            catalog.scope_identity("0::/app.slice/app-other-77.scope"),
            None
        );
    }
    #[test]
    fn browser_service_groups_helpers_but_preserves_separate_apps() {
        let browser = Identity::Executable("/opt/firefox/firefox".into());
        let other = Identity::Executable("/opt/editor".into());
        let catalog = Catalog {
            titles: BTreeMap::from([
                (browser.clone(), "Firefox".into()),
                (other.clone(), "Editor".into()),
            ]),
            desktop_ids: BTreeMap::from([("org.mozilla.firefox".into(), browser.clone())]),
        };
        let service = "0::/user.slice/app-org.mozilla.firefox@abc.service/content";
        let child = PathBuf::from("/opt/firefox/plugin-container");
        assert_eq!(catalog.grouped(child.clone(), service), browser);
        assert_eq!(catalog.grouped("/opt/editor".into(), service), other);
        assert_eq!(
            catalog.grouped(child.clone(), "0::/terminal.scope"),
            Identity::Executable(child)
        );
    }
    #[test]
    fn keeps_same_named_executables_separate_and_merges_installed_apps() {
        let a = Identity::Executable("/opt/a/client".into());
        let b = Identity::Executable("/opt/b/client".into());
        let catalog = Catalog {
            titles: BTreeMap::from([
                (a.clone(), "Client A".into()),
                (Identity::Desktop("other".into()), "Other".into()),
            ]),
            ..Default::default()
        };
        let apps = catalog.merge(BTreeMap::from([(a, vec![9, 3]), (b, vec![6])]));
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].name, "Client A");
        assert_eq!(apps[0].pids, [3, 9]);
        assert!(!apps[1].installed);
        assert!(apps[2].pids.is_empty());
    }
}
