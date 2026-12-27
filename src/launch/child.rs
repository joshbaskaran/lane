//! Runs after pasta created a private user and network namespace.
use super::*;
use rustix::fs::{MemfdFlags, memfd_create};
use std::{
    fs::{self, File},
    io::{Seek, Write},
    os::fd::AsRawFd,
    process::Stdio,
};

fn mapping(text: &str) -> io::Result<u32> {
    let fields = text.split_whitespace().collect::<Vec<_>>();
    if let ["0", id, "1"] = fields.as_slice()
        && let Ok(id) = id.parse::<u32>()
        && id > 0
    {
        return Ok(id);
    }
    Err(fail("Expected a private single-user mapping"))
}

fn rules(servers: &[IpAddr]) -> String {
    let mut rules = String::from(
        "table inet lane {\nchain outbound {\ntype filter hook output priority filter; policy drop;\noifname \"lo\" accept\n",
    );
    for ip in servers {
        let family = if ip.is_ipv4() { "ip" } else { "ip6" };
        rules.push_str(&format!(
            "oifname \"lane0\" {family} daddr {ip} meta l4proto {{ tcp, udp }} th dport 53 accept\n"
        ));
    }
    rules.push_str(r#"meta l4proto { tcp, udp } th dport 53 drop
ip daddr { 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16, 224.0.0.0/3 } drop
oifname "lane0" icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert } accept
ip6 daddr { fc00::/7, fe80::/10, ff00::/8 } drop
oifname "lane0" meta l4proto { tcp, udp } accept
}
}
"#);
    rules
}

pub(crate) fn filter(servers: &[IpAddr]) -> io::Result<()> {
    let mut nft = Command::new("/usr/bin/nft")
        .env_clear()
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .spawn()?;
    let written = nft
        .stdin
        .take()
        .ok_or_else(|| fail("Missing policy input"))?
        .write_all(rules(servers).as_bytes());
    let status = nft.wait()?;
    written?;
    if !status.success() {
        return Err(fail("Private network policy installation failed"));
    }
    Ok(())
}

fn config(cmd: &mut Command, path: &str, contents: &str) -> io::Result<File> {
    let mut file = File::from(memfd_create("lane-config", MemfdFlags::empty())?);
    file.write_all(contents.as_bytes())?;
    file.rewind()?;
    cmd.arg("--ro-bind-data")
        .arg(file.as_raw_fd().to_string())
        .arg(fs::canonicalize(path)?);
    Ok(file)
}

pub(super) fn execute(args: &[OsString]) -> io::Result<ExitCode> {
    let [parent, dns, program, tail @ ..] = args else {
        return Err(fail("Invalid internal launch"));
    };
    // A regular host root mapping must never be accepted, even if this
    // internal entry point is called directly.
    let uid = mapping(&fs::read_to_string("/proc/self/uid_map")?)?;
    let gid = mapping(&fs::read_to_string("/proc/self/gid_map")?)?;
    let original = parent
        .to_str()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| fail("Missing parent namespace"))?;
    if !Uid::current().is_root() || original == network_id()? {
        return Err(fail("Network namespace did not change"));
    }
    // pasta can exec its guest before the tap is configured.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while nix::net::if_::if_nametoindex("lane0").is_err() {
        if std::time::Instant::now() >= deadline {
            return Err(fail("Private lane0 interface did not appear"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let servers = dns
        .to_str()
        .unwrap_or("")
        .split(',')
        .map(str::parse::<IpAddr>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| fail("Invalid resolver address"))?;
    filter(&servers).map_err(|e| fail(format!("Private nft policy: {e}")))?;
    let mut bwrap = Command::new("/usr/bin/bwrap");
    bwrap.args([
        "--unshare-user",
        "--uid",
        &uid.to_string(),
        "--gid",
        &gid.to_string(),
        "--unshare-pid",
        "--unshare-ipc",
        "--die-with-parent",
        "--cap-drop",
        "ALL",
        "--bind",
        "/",
        "/",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/run",
    ]);
    let runtime = format!("/run/user/{uid}");
    bwrap
        .args(["--perms", "0700", "--dir", &runtime])
        .env("XDG_RUNTIME_DIR", &runtime);
    let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    for socket in [&wayland, "pulse/native", "pipewire-0"] {
        if socket.is_empty()
            || (socket != "pulse/native"
                && (socket.contains('/')
                    || !socket.starts_with("wayland-") && socket != "pipewire-0"))
        {
            continue;
        }
        let path = Path::new(&runtime).join(socket);
        if path.exists() {
            bwrap.arg("--ro-bind").arg(&path).arg(&path);
        }
    }
    let resolv = servers
        .iter()
        .map(|ip| format!("nameserver {ip}\n"))
        .collect::<String>();
    let nss = fs::read_to_string("/etc/nsswitch.conf")?
        .lines()
        .filter(|line| !line.trim_start().starts_with("hosts:"))
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        + "hosts: files dns\n";
    let _dns = config(&mut bwrap, "/etc/resolv.conf", &resolv)
        .map_err(|e| fail(format!("DNS mount: {e}")))?;
    let _nss = config(&mut bwrap, "/etc/nsswitch.conf", &nss)
        .map_err(|e| fail(format!("NSS mount: {e}")))?;
    bwrap.arg("--").arg(program).args(tail);
    // Both anonymous files stay open only until bubblewrap copies them.
    // Keep this namespace owner alive while the app runs in a nested
    // user namespace. A replacement tap must join the original owner.
    let status = bwrap.status()?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

#[test]
fn reject_initial_or_broad_user_mappings() {
    assert!(mapping("0 0 4294967295").is_err());
    assert!(mapping("0 0 1").is_err());
    assert!(mapping("0 1000 1\n1 2000 5").is_err());
    assert_eq!(mapping(" 0 1000 1\n").unwrap(), 1000);
}
