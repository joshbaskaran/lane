//! Authorize exact links for the lifetime of a launch. A replacement with
//! the same display name needs a fresh launch, especially for VPN devices.
use super::{Interface, Policy, family};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pin {
    pub name: String,
    pub index: u32,
}

impl Pin {
    pub fn capture(link: &Interface) -> Option<Self> {
        Some(Self {
            name: link.name.clone(),
            index: link.index?,
        })
    }

    pub fn matches(&self, link: &Interface) -> bool {
        link.index == Some(self.index) && link.name == self.name
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Selection {
    pub primary: Option<Pin>,
    pub backup: Option<Pin>,
}

impl Selection {
    pub fn capture(
        links: &[Interface],
        primary: &str,
        policy: Policy<&str>,
        initial: &Interface,
    ) -> Self {
        let pin = |name: &str| {
            links
                .iter()
                .find(|link| link.name == name)
                .and_then(Pin::capture)
        };
        // System fallback is a startup choice only. Never expand a live
        // session's permissions to an arbitrary future default route.
        let backup = match policy {
            Policy::Backup(other) => pin(other),
            Policy::Fallback if initial.name != primary => Pin::capture(initial),
            _ => None,
        };
        Self {
            primary: pin(primary),
            backup,
        }
    }

    pub fn choose<'a>(&self, links: &'a [Interface]) -> Option<&'a Interface> {
        [&self.primary, &self.backup]
            .into_iter()
            .flatten()
            .find_map(|pin| {
                links
                    .iter()
                    .find(|link| pin.matches(link) && (family(link, false) || family(link, true)))
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Report {
    pub pin: Option<Pin>,
    pub epoch: u32,
    pub bytes: Option<[u64; 2]>,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn link(name: &str, index: u32) -> Interface {
        Interface {
            name: name.into(),
            index: Some(index),
            up: true,
            running: true,
            addresses: vec!["192.0.2.1".parse().unwrap()],
            ..Default::default()
        }
    }

    #[test]
    fn strict_tunnel_loss_and_name_reuse_never_select_the_default() {
        let mut links = [link("vpn", 4), link("wifi", 5)];
        links[1].default_v4 = true;
        let policy = Selection::capture(&links, "vpn", Policy::Strict, &links[0]);
        assert_eq!(policy.choose(&links).unwrap().name, "vpn");
        links[0].running = false;
        assert!(policy.choose(&links).is_none());
        links[0].running = true;
        links[0].index = Some(8);
        assert!(policy.choose(&links).is_none());
    }

    #[test]
    fn named_failover_is_reversible_and_never_accepts_a_third_link() {
        let mut links = [link("eth", 2), link("wifi", 3), link("other", 4)];
        let policy = Selection::capture(&links, "eth", Policy::Backup("wifi"), &links[0]);
        links[0].addresses.clear();
        assert_eq!(policy.choose(&links).unwrap().name, "wifi");
        links[1].index = Some(7);
        assert!(policy.choose(&links).is_none());
        links[0].addresses.push("2001:db8::1".parse().unwrap());
        assert_eq!(policy.choose(&links).unwrap().name, "eth");
    }

    #[test]
    fn startup_fallback_cannot_follow_a_changed_default() {
        let mut links = [link("wifi", 3), link("other", 4)];
        let policy = Selection::capture(&links, "missing", Policy::Fallback, &links[0]);
        links[0].up = false;
        links[1].default_v4 = true;
        assert!(policy.choose(&links).is_none());
    }
}
