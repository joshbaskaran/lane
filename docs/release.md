# Linux preview checklist

**Local evaluation only.** No release, registry publication or distribution is authorized. Licensing remains undecided. Verified leak prevention is a separate requirement.

## Build and inspect

1. Start from a reviewed clean checkout. Record the commit, stable Rust version, native Linux target and lockfile. Use Python 3.11 or newer for the CLI checks and GNU tar, gzip and coreutils for packaging.
2. Run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace` and `cargo build --locked --workspace`. Check the dependency advisory job and document outstanding issues.
3. Run `python3 -IS tests/cli.py`. On an appropriate Linux desktop, run `/usr/bin/python3 -I tests/tray.py`, `cargo run --locked -- validate-routing`, `python3 -IS tests/accounting.py` and `python3 -IS tests/workstation.py`. Use disposable namespaces for all failures. Check native Wayland behavior separately, including keyboard navigation and a narrow window.
4. Run `packaging/preview.sh` from the checkout. It builds a locked optimized binary, stages selected documentation and the user unit, unpacks the archive and verifies both the binary and CLI contract. The script sets no system preferences. It replaces a previous preview of the same version and target under target/preview.
5. In target/preview, run `sha256sum -c *.sha256` to check local integrity. Inspect BUILD.txt and the archive contents. The digest is unsigned. A developer build depends on host libraries and toolchain versions. Do not assume binary reproducibility across machines.

## Before public release

- Resolve licensing and third-party notices. Review the dependency advisory results, supported distributions and minimum kernel and desktop requirements.
- Require independent validation of strict routing and DNS failure behavior, including real dual-stack egress, VPN loss, helper exit and recovery. The isolated checks and [defensive review](security.md) are partial evidence.
- Verify hosted CI and native desktop accessibility, review upgrade and rollback behavior with disposable history, and approve a signing and distribution process. No preview job uploads an artifact.
