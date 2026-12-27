//! Local, read-only Linux inventory. No network requests or process arguments.
pub mod applications;
pub mod networks;

#[cfg(test)]
mod tests {
    #[test]
    fn local_inventory_contains_the_current_process_and_loopback() -> std::io::Result<()> {
        let apps = super::applications::Catalog::load().running()?;
        assert!(apps.iter().any(|a| a.pids.contains(&std::process::id())));
        let interfaces = super::networks::discover()?;
        assert!(interfaces.iter().any(|n| n.kind == "Loopback"));
        Ok(())
    }
}
