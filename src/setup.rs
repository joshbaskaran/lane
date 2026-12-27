//! Inventory only. A passing check never implies traffic can reach the Internet.
use std::{
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
};
#[derive(serde::Serialize)]
pub struct Check {
    pub name: &'static str,
    pub available: bool,
    pub required: bool,
    pub guidance: &'static str,
}

pub fn checks() -> Vec<Check> {
    let mut rows = Vec::new();
    for (name, package, required) in [
        (
            "/usr/bin/pasta",
            "Install passt with pasta outbound interface support.",
            true,
        ),
        (
            "/usr/bin/bwrap",
            "Install Bubblewrap for private application mounts.",
            true,
        ),
        (
            "/usr/bin/unshare",
            "Install util-linux for user and network namespaces.",
            true,
        ),
        (
            "/usr/bin/nft",
            "Install nftables for filtering inside the launch.",
            true,
        ),
        (
            "/usr/bin/resolvectl",
            "Install systemd-resolved for link-specific DNS.",
            true,
        ),
        (
            "/usr/bin/ss",
            "Install iproute2 for optional TCP accounting.",
            false,
        ),
    ] {
        rows.push(Check {
            name,
            available: fs::metadata(name)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0),
            required,
            guidance: package,
        });
    }
    rows.push(Check {
        name: "/dev/net/tun",
        available: fs::metadata("/dev/net/tun").is_ok_and(|m| m.file_type().is_char_device()),
        required: true,
        guidance: "Check Linux TUN support and device access.",
    });
    rows.push(Check {
        name: "Desktop user",
        available: !nix::unistd::Uid::current().is_root()
            && nix::unistd::Uid::current() == nix::unistd::Uid::effective(),
        required: true,
        guidance: "Run Lane as your regular desktop user.",
    });
    rows
}
pub fn ready(rows: &[Check]) -> bool {
    rows.iter().all(|r| !r.required || r.available)
}

#[test]
fn optional_components_do_not_block_launch_checks() {
    let mut rows = checks();
    for r in &mut rows {
        r.available = r.required;
    }
    assert!(ready(&rows));
    rows[0].available = false;
    assert!(!ready(&rows));
}
