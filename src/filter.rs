use crate::demo::{APPS, Demo};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Strict,
    DefaultRoute,
    Blocked,
}

impl Filter {
    pub const OPTIONS: [(Self, &str); 4] = [
        (Self::All, "All"),
        (Self::Strict, "Strict"),
        (Self::DefaultRoute, "Default"),
        (Self::Blocked, "Blocked"),
    ];

    pub fn results(self, demo: &Demo, query: &str, network: Option<usize>) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        (0..APPS.len())
            .filter(|&a| {
                // Keep pinned apps discoverable even when their link is offline.
                let target = demo.rules[a].or_else(|| demo.route(a));
                APPS[a].to_lowercase().contains(&query)
                    && (network.is_none() || network == target)
                    && match self {
                        Self::All => true,
                        Self::Strict => {
                            demo.rules[a].is_some()
                                && demo.policies[a] == crate::demo::Policy::Strict
                        }
                        Self::DefaultRoute => demo.rules[a].is_none(),
                        Self::Blocked => demo.route(a).is_none(),
                    }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combines_search_with_assignment_and_network() {
        let demo = Demo::default();
        assert_eq!(Filter::Strict.results(&demo, " FiRE ", Some(1)), [0]);
        assert!(Filter::DefaultRoute.results(&demo, "fire", None).is_empty());
        assert_eq!(Filter::DefaultRoute.results(&demo, "", Some(0)), [3, 4]);
        assert!(Filter::All.results(&demo, "unknown", None).is_empty());
    }
    #[test]
    fn offline_pins_stay_visible_while_defaults_move() {
        let mut demo = Demo::default();
        demo.online[0] = false;
        assert_eq!(Filter::Blocked.results(&demo, "", Some(0)), [1]);
        assert_eq!(Filter::All.results(&demo, "", Some(1)), [0, 3, 4]);
        demo.rules[1] = None;
        assert!(Filter::Blocked.results(&demo, "", None).is_empty());
        demo.online.fill(false);
        assert_eq!(Filter::Blocked.results(&demo, "", None).len(), APPS.len());
    }
}
