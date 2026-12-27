use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags as Flags};
use std::{collections::BTreeMap, fs, io, net::IpAddr, path::Path};

#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct Interface {
    pub name: String,
    pub index: Option<u32>,
    pub kind: String,
    pub internal: bool,
    pub up: bool,
    pub running: bool,
    pub addresses: Vec<IpAddr>,
    pub addresses_unavailable: bool,
    pub counters: Option<[u64; 2]>,
    pub default_v4: bool,
    pub default_v6: bool,
}

fn ipv4_default(line: &str) -> Option<&str> {
    let cols: Vec<_> = line.split_whitespace().collect();
    if cols.len() < 8 || cols[1] != "00000000" || cols[7] != "00000000" {
        return None;
    }
    let flags = u32::from_str_radix(cols[3], 16).ok()?;
    (flags & 0x201 == 1).then_some(cols[0])
}
fn ipv6_default(line: &str) -> Option<&str> {
    let cols: Vec<_> = line.split_whitespace().collect();
    if cols.len() != 10 || cols[0] != "00000000000000000000000000000000" || cols[1] != "00" {
        return None;
    }
    let flags = u32::from_str_radix(cols[8], 16).ok()?;
    (flags & 0x201 == 1).then_some(cols[9])
}

fn number<T: std::str::FromStr>(dir: &Path, file: &str) -> Option<T> {
    fs::read_to_string(dir.join(file)).ok()?.trim().parse().ok()
}

fn inspect(name: &str, flags: Flags) -> Interface {
    let path = Path::new("/sys/class/net").join(name);
    let loopback = flags.contains(Flags::IFF_LOOPBACK);
    let bridge = path.join("bridge").exists();
    let kind = if loopback {
        "Loopback"
    } else if path.join("wireless").exists() || path.join("phy80211").exists() {
        "Wi-Fi"
    } else if bridge {
        "Bridge"
    } else if flags.contains(Flags::IFF_POINTOPOINT) || path.join("tun_flags").exists() {
        "Tunnel"
    } else if !path.join("device").exists() {
        "Virtual"
    } else if number::<u32>(&path, "type") == Some(1) {
        "Ethernet"
    } else {
        "Network"
    };
    let counters = number(&path, "statistics/rx_bytes")
        .zip(number(&path, "statistics/tx_bytes"))
        .map(|(rx, tx)| [rx, tx]);
    Interface {
        name: name.to_string(),
        index: nix::net::if_::if_nametoindex(name)
            .ok()
            .or_else(|| number(&path, "ifindex")),
        kind: kind.into(),
        internal: loopback
            || name.starts_with("veth")
            || (bridge
                && (name.starts_with("docker")
                    || name.starts_with("br-")
                    || name.starts_with("virbr"))),
        up: flags.contains(Flags::IFF_UP),
        running: flags.contains(Flags::IFF_RUNNING),
        counters,
        ..Default::default()
    }
}

pub fn discover() -> io::Result<Vec<Interface>> {
    let mut links = BTreeMap::new();
    if let Ok(entries) = getifaddrs() {
        for entry in entries {
            let name = entry.interface_name;
            let link = links
                .entry(name.clone())
                .or_insert_with(|| inspect(&name, entry.flags));
            if let Some(addr) = entry.address
                && let Some(ip) = addr
                    .as_sockaddr_in()
                    .map(|s| IpAddr::V4(s.ip()))
                    .or_else(|| addr.as_sockaddr_in6().map(|s| IpAddr::V6(s.ip())))
            {
                link.addresses.push(ip);
            }
        }
    } else {
        // Restricted desktops may expose link state through sysfs only.
        for entry in fs::read_dir("/sys/class/net")?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(raw) = fs::read_to_string(entry.path().join("flags")) else {
                continue;
            };
            let Ok(bits) = i32::from_str_radix(raw.trim().trim_start_matches("0x"), 16) else {
                continue;
            };
            let mut link = inspect(&name, Flags::from_bits_truncate(bits));
            link.running = number::<u8>(&entry.path(), "carrier") == Some(1);
            link.addresses_unavailable = true;
            links.insert(name, link);
        }
    }
    for name in fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
        .filter_map(ipv4_default)
    {
        if let Some(link) = links.get_mut(name) {
            link.default_v4 = true;
        }
    }
    for name in fs::read_to_string("/proc/net/ipv6_route")
        .unwrap_or_default()
        .lines()
        .filter_map(ipv6_default)
    {
        if let Some(link) = links.get_mut(name) {
            link.default_v6 = true;
        }
    }
    let mut links: Vec<_> = links.into_values().collect();
    for link in &mut links {
        link.addresses.sort_unstable();
        link.addresses.dedup();
        if link.default_v4 || link.default_v6 {
            link.internal = false;
        }
    }
    links.sort_by_key(|link| {
        (
            !(link.default_v4 || link.default_v6),
            !link.running,
            link.internal,
        )
    });
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_marks_active_default_routes() {
        assert_eq!(
            ipv4_default("eth0 00000000 0100000A 0003 0 0 0 00000000"),
            Some("eth0")
        );
        assert_eq!(
            ipv4_default("eth0 00000000 00000000 0001 0 0 0 00000080"),
            None
        );
        let line = "00000000000000000000000000000000 00 0 00 0 01 0 0 00000003 wg0";
        assert_eq!(ipv6_default(line), Some("wg0"));
        assert_eq!(ipv6_default(&line.replace("00000003", "00200201")), None);
        assert_eq!(ipv4_default("bad"), None);
    }
}
