//! Shared route selection for the simulator, live previews and isolated checks.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Policy<T = usize> {
    #[default]
    Strict,
    Fallback,
    Backup(T),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision<T> {
    Route(T),
    System,
    Block,
}

impl<T: Clone> Policy<T> {
    pub fn resolve(&self, primary: &T, available: impl Fn(&T) -> bool) -> Decision<T> {
        if available(primary) {
            return Decision::Route(primary.clone());
        }
        match self {
            Self::Fallback => Decision::System,
            Self::Backup(backup) if available(backup) => Decision::Route(backup.clone()),
            _ => Decision::Block,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn priority_never_uses_an_unselected_network() {
        let policy = Policy::Backup("second");
        assert_eq!(policy.resolve(&"first", |_| true), Decision::Route("first"));
        assert_eq!(
            policy.resolve(&"first", |n| *n == "second"),
            Decision::Route("second")
        );
        assert_eq!(policy.resolve(&"first", |n| *n == "third"), Decision::Block);
        assert_eq!(
            Policy::Fallback.resolve(&"first", |_| false),
            Decision::System
        );
        assert_eq!(Policy::Strict.resolve(&"first", |_| false), Decision::Block);
    }
}
