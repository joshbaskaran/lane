pub const NETWORKS: [&str; 3] = ["Ethernet", "Wi-Fi", "Personal VPN"];
pub const APPS: [&str; 5] = ["Firefox", "Steam", "Discord", "Spotify", "Signal"];

pub const WINDOW: usize = 60;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traffic {
    pub down: u64,
    pub up: u64,
}
impl std::ops::AddAssign for Traffic {
    fn add_assign(&mut self, other: Self) {
        self.down += other.down;
        self.up += other.up;
    }
}
pub type History = [Traffic; WINDOW];

pub type Breakdown = [[Traffic; NETWORKS.len()]; APPS.len()];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Policy {
    #[default]
    Strict,
    Fallback,
    Backup(usize),
}

pub struct Demo {
    pub policies: [Policy; 5],
    pub temporary: [bool; 5],
    pub online: [bool; 3],
    pub rules: [Option<usize>; 5],
    pub apps: [History; 5],
    pub networks: [History; 3],
    pub totals: Breakdown,
    recent: std::collections::VecDeque<Breakdown>,
    tick: usize,
}

pub const DEFAULT_RULES: [Option<usize>; 5] = [Some(1), Some(0), Some(2), None, None];

impl Default for Demo {
    fn default() -> Self {
        Self::with_rules(DEFAULT_RULES, Default::default())
    }
}
impl Demo {
    pub fn with_rules(rules: [Option<usize>; 5], policies: [Policy; 5]) -> Self {
        let mut demo = Self {
            policies,
            temporary: [false; 5],
            online: [true; 3],
            rules,
            apps: [[Traffic::default(); WINDOW]; 5],
            networks: [[Traffic::default(); WINDOW]; 3],
            totals: Default::default(),
            recent: Default::default(),
            tick: 0,
        };
        // Populate the demo preview without charging pre-launch traffic.
        for _ in 0..WINDOW {
            demo.advance();
        }
        demo.totals = Default::default();
        demo.recent.clear();
        demo
    }
}

impl Demo {
    pub fn route(&self, app: usize) -> Option<usize> {
        match self.rules[app] {
            Some(i) if self.online[i] => Some(i),
            Some(_) => match self.policies[app] {
                Policy::Strict => None,
                Policy::Fallback => self.online.iter().position(|up| *up),
                Policy::Backup(i) => self.online[i].then_some(i),
            },
            None => self.online.iter().position(|up| *up),
        }
    }
    pub fn assign(&mut self, a: usize, choice: Option<usize>) {
        if self.rules[a] != choice {
            self.rules[a] = choice;
            if choice.is_none() {
                self.temporary[a] = false;
            }
            self.policies[a] = Policy::Strict;
        }
    }
    pub fn saved_rules(&self) -> ([Option<usize>; 5], [Policy; 5]) {
        let mut rules = self.rules;
        let mut policies = self.policies;
        for (a, temporary) in self.temporary.iter().enumerate() {
            if *temporary {
                rules[a] = None;
                policies[a] = Policy::Strict;
            }
        }
        (rules, policies)
    }

    pub fn rate(&self, app: usize) -> Traffic {
        if self.route(app).is_none() {
            return Traffic::default();
        }
        let t = self.tick as f64;
        let sample = |base: f64, phase: f64| {
            let x = t + phase;
            (base
                * (0.74
                    + 0.23 * (x * 0.32).sin()
                    + 0.14 * (x * 0.87).cos()
                    + 0.09 * (x * 1.91).sin())) as u64
        };
        Traffic {
            down: sample([2100., 24600., 120., 320., 8.][app], app as f64 * 11.),
            up: sample([340., 1200., 84., 18., 6.][app], app as f64 * 17. + 8.),
        }
    }
    pub fn network_rate(&self, n: usize) -> Traffic {
        let mut sum = Traffic::default();
        for a in 0..APPS.len() {
            if self.route(a) == Some(n) {
                sum += self.rate(a)
            }
        }
        sum
    }
    pub fn recent(&self) -> impl DoubleEndedIterator<Item = &Breakdown> {
        self.recent.iter()
    }

    pub fn usage(&self, seconds: Option<usize>) -> Breakdown {
        let Some(seconds) = seconds else {
            return self.totals;
        };
        let mut result = Breakdown::default();
        for sample in self.recent.iter().rev().take(seconds) {
            for (row, source) in result.iter_mut().zip(sample) {
                for (value, amount) in row.iter_mut().zip(source) {
                    *value += *amount;
                }
            }
        }
        result
    }

    pub fn advance(&mut self) {
        let mut sample = Breakdown::default();
        for history in &mut self.networks {
            history.rotate_left(1);
            history[WINDOW - 1] = Traffic::default();
        }
        for (app, row) in sample.iter_mut().enumerate() {
            let rate = self.rate(app);
            self.apps[app].rotate_left(1);
            self.apps[app][WINDOW - 1] = rate;
            if let Some(net) = self.route(app) {
                self.networks[net][WINDOW - 1] += rate;
                self.totals[app][net] += rate;
                row[net] = rate;
            }
        }
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(sample);
        self.tick += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_pin_only_affects_the_current_session() {
        let mut demo = Demo::default();
        demo.temporary[0] = true;
        demo.policies[0] = Policy::Backup(2);
        let (rules, policies) = demo.saved_rules();
        assert_eq!(demo.route(0), Some(1));
        assert_eq!(rules[0], None);
        assert_eq!(policies[0], Policy::Strict);
        assert_eq!(rules[1], demo.rules[1]);
        demo.assign(0, None);
        assert!(!demo.temporary[0]);
    }
    #[test]
    fn backup_never_uses_an_unlisted_route() {
        let mut d = Demo::default();
        d.policies[0] = Policy::Backup(2);
        d.online[1] = false;
        assert_eq!(d.route(0), Some(2));
        d.online[2] = false;
        assert_eq!(d.route(0), None);
        d.policies[0] = Policy::Fallback;
        assert_eq!(d.route(0), Some(0));
        d.online[1] = true;
        assert_eq!(d.route(0), Some(1));
        d.assign(0, Some(0));
        assert_eq!(d.policies[0], Policy::Strict);
    }
    #[test]
    fn usage_excludes_preview_and_keeps_the_original_route() {
        let mut demo = Demo::default();
        assert_eq!(demo.usage(Some(WINDOW)), Breakdown::default());
        demo.advance();
        let first = demo.totals[0][1];
        demo.rules[0] = Some(2);
        for _ in 0..WINDOW {
            demo.advance();
        }
        assert_eq!(demo.usage(None)[0][1], first);
        assert_eq!(demo.usage(Some(WINDOW))[0][1], Traffic::default());
        assert_eq!(demo.usage(Some(WINDOW))[0][2], demo.totals[0][2]);
        assert!(demo.usage(Some(10))[0][2].up < demo.totals[0][2].up);
    }
    #[test]
    fn disconnect_blocks_pinned_apps_and_moves_default_traffic() {
        let mut demo = Demo::default();
        demo.online[0] = false;
        demo.advance();
        assert_eq!(demo.rate(1), Traffic::default());
        assert_eq!(demo.totals[1], [Traffic::default(); 3]);
        assert!(demo.totals[3][1].down > 0);
        demo.online.fill(false);
        assert_eq!(demo.route(3), None);
    }
    #[test]
    fn reassignment_preserves_history() {
        let mut demo = Demo::default();
        demo.advance();
        let old = demo.totals[0][1];
        demo.rules[0] = Some(2);
        demo.advance();
        assert_eq!(demo.totals[0][1], old);
        assert!(demo.totals[0][2].up > 0);
    }

    #[test]
    fn history_tracks_both_directions_and_expires() {
        let mut demo = Demo::default();
        let first = demo.network_rate(0);
        demo.advance();
        assert_eq!(demo.networks[0][WINDOW - 1], first);
        let mut sum = Traffic::default();
        for a in [1, 3, 4] {
            sum += demo.apps[a][WINDOW - 1];
        }
        assert_eq!(first, sum);
        assert!(sum.up > 0 && sum.down > 0);
        demo.online[0] = false;
        for _ in 0..WINDOW {
            demo.advance()
        }
        assert_eq!(demo.networks[0], [Traffic::default(); WINDOW]);
        assert_eq!(demo.apps[1], demo.networks[0]);
    }
}
