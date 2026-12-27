//! Shared file policy for the GUI, CLI and optional user daemon.
use super::Result;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub(crate) fn directory(dir: &Path, create: bool) -> Result<()> {
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != nix::unistd::Uid::effective().as_raw()
        || meta.mode() & 0o022 != 0
    {
        return Err(
            "Lane needs a user-owned data directory without group or public write access".into(),
        );
    }
    Ok(())
}

fn checked(dir: &Path, name: &str, create: bool, write: bool) -> Result<File> {
    directory(dir, create)?;
    let file = File::options()
        .read(true)
        .write(write)
        .create(create)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(dir.join(name))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != nix::unistd::Uid::effective().as_raw()
    {
        return Err("Expected a private regular file owned by this user".into());
    }
    // Upgrade existing databases on a writable open, never during CLI reads.
    if write && meta.mode() & 0o077 != 0 {
        file.set_permissions(Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

pub fn lock(dir: &Path, create: bool) -> Result<File> {
    checked(dir, "usage.lock", create, true)
}

pub enum Access {
    Create,
    Existing,
    ReadOnly,
}

pub fn database(dir: &Path, name: &str, access: Access) -> Result<Connection> {
    let write = !matches!(access, Access::ReadOnly);
    let _file = checked(dir, name, matches!(access, Access::Create), write)?;
    let mode = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        dir.canonicalize()?.join(name),
        mode | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_only_writes_and_non_mutating_reads() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "lane-private-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let path = dir.join("usage.sqlite3");
        assert!(database(&dir, "usage.sqlite3", Access::ReadOnly).is_err());
        assert!(!dir.exists());
        let db = database(&dir, "usage.sqlite3", Access::Create)?;
        db.execute_batch("CREATE TABLE test(id INTEGER)")?;
        assert_eq!(
            db.query_row("PRAGMA trusted_schema", [], |r| r.get::<_, i32>(0))?,
            0
        );
        drop(db);
        assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
        assert_eq!(lock(&dir, true)?.metadata()?.mode() & 0o777, 0o600);
        fs::set_permissions(&path, Permissions::from_mode(0o644))?;
        let reader = database(&dir, "usage.sqlite3", Access::ReadOnly)?;
        assert!(reader.execute("INSERT INTO test VALUES(1)", []).is_err());
        assert_eq!(path.metadata()?.mode() & 0o777, 0o644);
        drop(reader);
        drop(database(&dir, "usage.sqlite3", Access::Existing)?);
        assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
        std::os::unix::fs::symlink(&path, dir.join("demo.sqlite3"))?;
        assert!(database(&dir, "demo.sqlite3", Access::Create).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
