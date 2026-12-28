//! Inventory hints only. Never authorize routing from scope names or desktop files.
use super::Identity;
use std::{fs::File, io::Read, path::Path};

fn app_id(value: &str) -> Option<u32> {
    let id = value.parse::<u32>().ok()?;
    (id != 0 && id.to_string() == value).then_some(id)
}

pub(super) fn steam_entry(exec: &str) -> Option<Identity> {
    let mut words = exec.split_ascii_whitespace();
    let launcher = words.next()?.trim_matches('"');
    if Path::new(launcher).file_name()? != "steam" {
        return None;
    }
    let arg = words.next()?;
    let id = if arg == "-applaunch" {
        words.next()?
    } else {
        arg.strip_prefix("steam://rungameid/")
            .or_else(|| arg.strip_prefix("steam://run/"))?
    };
    words
        .next()
        .is_none()
        .then(|| app_id(id).map(Identity::Steam))?
}

fn steam_scope(cgroup: &str) -> Option<u32> {
    let unified = cgroup.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let mut ids = unified.split('/').filter_map(|part| {
        let unit = part.strip_prefix("app-steam-")?.strip_suffix(".scope")?;
        // app-steam-<number>.scope may identify a launcher instance, not a game.
        if let Some(id) = unit.strip_prefix("gameid-") {
            return app_id(id);
        }
        let (id, instance) = unit.strip_prefix("app")?.split_once('-')?;
        app_id(instance)?;
        app_id(id)
    });
    let id = ids.next()?;
    ids.all(|other| other == id).then_some(id)
}

fn wine_image(maps: &str, scope: Option<u32>) -> Option<Identity> {
    let mut images = std::collections::BTreeSet::new();
    let mut prefix = None;
    for line in maps.lines() {
        let Some((fields, path)) = line.split_once('/') else {
            continue;
        };
        let mut columns = fields.split_ascii_whitespace();
        let perms = columns.nth(1)?;
        let offset = columns.next()?;
        if columns.nth(1)? == "0" {
            continue;
        }
        let path = format!("/{path}");
        if let Some((_, rest)) = path.split_once("/steamapps/compatdata/")
            && let Some((id, _)) = rest.split_once("/pfx/")
            && id != "0"
        {
            let id = app_id(id)?;
            if prefix.replace(id).is_some_and(|old| old != id) {
                return None;
            }
        }
        // Some Proton loaders retain only the file-backed PE header.
        if (perms.contains('x') || (perms == "r--p" && offset == "00000000"))
            && path.to_ascii_lowercase().ends_with(".exe")
        {
            images.insert(path);
        }
    }
    if let (Some(a), Some(b)) = (scope, prefix)
        && a != b
    {
        return None;
    }
    if let Some(id) = scope.or(prefix) {
        return Some(Identity::Steam(id));
    }
    if images.len() != 1 {
        return None;
    }
    images.pop_first().map(|path| Identity::Wine(path.into()))
}

pub(super) fn identify(dir: &Path, exe: &Path, cgroup: &str) -> Option<Identity> {
    let scope = steam_scope(cgroup);
    match exe.file_name()?.to_str()? {
        "wine" | "wine64" | "wine-preloader" | "wine64-preloader" => {
            let mut maps = String::new();
            const LIMIT: u64 = 4 * 1024 * 1024;
            File::open(dir.join("maps"))
                .ok()?
                .take(LIMIT + 1)
                .read_to_string(&mut maps)
                .ok()?;
            if maps.len() as u64 > LIMIT {
                return None;
            }
            wine_image(&maps, scope)
        }
        "steam" | "steamwebhelper" => None,
        _ => scope.map(Identity::Steam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_scopes_and_launchers_are_specific() {
        assert_eq!(
            steam_entry("/usr/bin/steam steam://rungameid/238960"),
            Some(Identity::Steam(238960))
        );
        assert_eq!(
            steam_entry("steam -applaunch 42"),
            Some(Identity::Steam(42))
        );
        assert_eq!(steam_entry("steam steam://rungameid/42 --extra"), None);
        assert_eq!(
            steam_scope("0::/app-steam-gameid-238960.scope/sub"),
            Some(238960)
        );
        assert_eq!(
            steam_scope("0::/app.slice/app-steam-app238960-35615.scope"),
            Some(238960)
        );
        for name in [
            "app-steam-app238960-bad.scope",
            "app-steam-app0-123.scope",
            "app-steam-238960.scope",
            "app-steam-gameid-0.scope",
            "app-steam-12-other.scope",
            "app-steam-gameid-1.scope/app-steam-gameid-2.scope",
        ] {
            assert_eq!(steam_scope(&format!("0::/{name}")), None);
        }
    }

    #[test]
    fn wine_uses_unique_mapped_image_and_proton_prefix() {
        let a = "1000-2000 r-xp 0 08:00 11 /games/One/Game Client.exe";
        let header = "1000-2000 r--p 00000000 00:25 123 /Game/PathOfExileSteam.exe";
        assert_eq!(
            wine_image(header, Some(238960)),
            Some(Identity::Steam(238960))
        );
        assert_eq!(
            wine_image(header, None),
            Some(Identity::Wine("/Game/PathOfExileSteam.exe".into()))
        );
        let zero = header.replace("/Game/", "/steamapps/compatdata/0/pfx/Game/");
        assert_eq!(
            wine_image(&zero, None),
            Some(Identity::Wine(
                "/steamapps/compatdata/0/pfx/Game/PathOfExileSteam.exe".into()
            ))
        );
        let b = a.replace("One", "Two");
        assert_ne!(wine_image(a, None), wine_image(&b, None));
        assert_eq!(wine_image(&format!("{a}\n{b}"), None), None);
        let proton =
            format!("{a}\n3000-4000 r--p 0 08:00 12 /steamapps/compatdata/42/pfx/drive_c/foo.dll");
        assert_eq!(wine_image(&proton, None), Some(Identity::Steam(42)));
        assert_eq!(wine_image(&proton, Some(43)), None);
        assert_eq!(wine_image(&a.replace("r-xp", "r--p"), None), None);
    }
}
