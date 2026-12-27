pub const NETWORKS: [&str; 3] = ["Ethernet", "Wi-Fi", "Personal VPN"];
pub const APPS: [&str; 5] = ["Firefox", "Steam", "Discord", "Spotify", "Signal"];

pub struct Demo {
    pub online: [bool; 3],
    pub rules: [Option<usize>; 5],
    pub downloaded: [[u64; 3]; 5],
    tick: usize,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            online: [true; 3],
            rules: [Some(1), Some(0), Some(2), None, None],
            downloaded: Default::default(),
            tick: 0,
        }
    }
}

impl Demo {
    pub fn route(&self, app: usize) -> Option<usize> {
        match self.rules[app] {
            Some(i) => self.online[i].then_some(i),
            None => self.online.iter().position(|up| *up),
        }
    }
    pub fn rate(&self, app: usize) -> u64 {
        if self.route(app).is_none() {
            return 0;
        }
        [2100, 24600, 120, 320, 8][app] * (75 + ((self.tick * 17 + app * 23) % 51) as u64) / 100
    }
    pub fn advance(&mut self) {
        for app in 0..APPS.len() {
            if let Some(net) = self.route(app) {
                self.downloaded[app][net] += self.rate(app);
            }
        }
        self.tick = (self.tick + 1) % 51;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnect_blocks_pinned_apps_and_moves_default_traffic() {
        let mut demo = Demo::default();
        demo.online[0] = false;
        demo.advance();
        assert_eq!(demo.rate(1), 0);
        assert_eq!(demo.downloaded[1], [0; 3]);
        assert!(demo.downloaded[3][1] > 0);
        demo.online.fill(false);
        assert_eq!(demo.route(3), None);
    }
    #[test]
    fn reassignment_preserves_history() {
        let mut demo = Demo::default();
        demo.advance();
        let old = demo.downloaded[0][1];
        demo.rules[0] = Some(2);
        demo.advance();
        assert_eq!(demo.downloaded[0][1], old);
        assert!(demo.downloaded[0][2] > 0);
    }
}
