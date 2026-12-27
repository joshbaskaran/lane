# Lane session handoff

Implementation baseline is `80fb38a` on `main`, following `82f0868`. The working tree was clean before this document. Check `git status --short` and `git log -5 --oneline` for later changes.

**Resume at M8.** Lane can discover real Linux applications and networks, preview assignments and validate kernel routing for cooperating UDP clients inside a disposable namespace. **Lane cannot yet route a real desktop application.** The next engineering question is how to associate traffic with a selected application reliably and safely.

## Suggested first message for the next session

> Read AGENTS.md and docs/handoff.md, then continue Lane at M8. Focus on trusted process identity and application-specific traffic classification in disposable Linux namespaces. Start with a reproducible two-process test and keep the UI honest about what is enforced. Continue polishing the GPUI experience. Verify and commit coherent changes as you go. Leave host networking and privileged services untouched.

## Working agreements

- Read [AGENTS.md](../AGENTS.md), [roadmap](roadmap.md), [product goals](product.md), [architecture](architecture.md) and [design](design.md). The [README](../README.md) covers usage and service setup.
- The product interview is complete. Make routine decisions independently. Ask before changing agreed behavior, materially expanding scope or changing a public API.
- Keep tests isolated. Never disconnect host interfaces or alter host routes, firewall rules or privileged services without explicit authorization. Document recovery before enforcement. No permanent service was installed during development.
- Commit verified changes incrementally using imperative `type(scope): subject` messages within 72 characters. Review staged diffs. Hooks are configured here. Fresh clones need `git config --local core.hooksPath .githooks`. Never bypass checks, push or rewrite history without authorization.
- Linux first, Rust 2024, one Cargo-installable executable, GPUI 0.3 and gpui-component 1.1. Standard desktop libraries are acceptable. Keep assets embedded where practical. The development machine runs Fedora KDE on Wayland. Licensing is deliberately undecided.
- Keep everything local. No accounts, telemetry, traffic payloads or browsing history. The user values polished, intuitive UI and optional traffic visibility throughout development.

## What works today

| Surface | Actual behavior | Start reading |
| --- | --- | --- |
| Demo | Default launch. Six views, simulated assignments, graphs, app search and filters, network personalization and SQLite history. | `src/ui.rs`, `src/ui/`, `src/demo.rs`, `src/storage.rs` |
| This device | Read-only Linux links, addresses, counters and current-user process groups. Installed apps come from desktop entries. Launcher, Flatpak and game matching is best effort. | `src/discovery/`, `src/ui/device.rs` |
| Service | Optional unprivileged per-user daemon. Protocol v1 supports status, snapshot and subscription. Both peers check the UID. The GUI falls back to direct scanning and reconnects automatically. | `src/ipc/`, `src/cli.rs`, `packaging/systemd/user/lane.service` |
| Assignment previews | Expand a live app to select a primary, strict blocking, system fallback or one backup. IPv4 and IPv6 predictions use link state and addresses. Drafts survive tab changes within the window. | `src/ui/device/plans.rs`, `src/routing.rs` |
| Routing lab | Runs the same fixed isolated checks from the GUI or CLI. It never launches selected apps or passes draft identities to the child. | `src/validation.rs`, `src/routing.rs` |

Keep the three data sources separate. Demo preferences, rules and daily totals live in `$XDG_DATA_HOME/lane/demo.sqlite3` or `~/.local/share/lane/demo.sqlite3`. Demo identifiers are fixed array indices. Live inventory and drafts stay in memory. The validator uses two dummy links and four synthetic client marks. Live interface rates are real, while per-app traffic and persistent analytics are demo-only.

## Reproduce and verify

Run from the repository root. The daemon is optional. Run it in a separate terminal for the three service queries and stop it with Ctrl+C.

```sh
cargo run --locked -- --demo
cargo run --locked -- --live
cargo run --locked -- daemon
cargo run --locked -- status
cargo run --locked -- networks
cargo run --locked -- applications
cargo run --locked -- validate-routing
```

```sh
cargo fmt --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cargo build --locked
```

The last implementation pass had **30 passing tests**, clean formatting, Clippy and build. The sandbox blocks Unix sockets and netlink. The full suite and validator passed with approved execution outside the sandbox as the ordinary desktop user. Do not use sudo. Validation requires unprivileged user and network namespaces, IPv6, dummy links and iproute2 at `/usr/bin/ip`. If isolation fails, stop the check and report the limitation.

The validator verified independent IPv4 and IPv6 egress, reassignment and rollback, missing IPv6 routes, strict rejection, fallback, backup and recovery for new UDP sockets. A temporary GUI fixture exercised the expanded editor and asynchronous validation path and was removed. Desktop checks were smoke tests. Full visual, keyboard and mouse acceptance remains open. The optional systemd user unit was verified using a temporary Cargo home. GitHub Actions was configured but has not been verified remotely.

## Next engineering priorities

1. **Close the process attribution gap.** The current validator sets SO_MARK on its own sockets. Build an isolated fixture with two independent client processes targeting the same destination. Demonstrate that a selected client changes egress while its peer stays put. Check PID reuse, exit, child processes, executable replacement and unrelated apps sharing a display name. Keep desktop labels and PIDs out of authorization decisions.
2. **Evaluate enforcement mechanisms before committing to one.** Cgroups v2, eBPF, policy routing and nftables are candidates. No production classifier has been selected. Moving a process may leave existing sockets behind. If a test requires host cgroup changes or broader privileges, pause for authorization or use a disposable VM.
3. **Extend failure coverage.** Test TCP, already-open connections, IPv4 and IPv6 independently, shared DNS resolvers, localhost, LAN exceptions, daemon failure and cleanup. Strict mode must fail closed when isolation cannot be guaranteed. Keep fallback explicit. Distinguish a planned route, an observed route and verified enforcement in the UI.
4. **Design the privileged boundary separately.** The current daemon refuses root. Its same-UID protocol is for discovery only. Future privileged setup needs a root-owned executable, narrow operations, authorization, version checks and rollback. Never elevate a user-writable Cargo binary as a system service.
5. **Continue M9–M11 once the evidence supports it.** Real per-app accounting, VPN overhead and unattributed traffic, history and allowance warnings, onboarding, tray integration, release hardening and UI acceptance remain. Keep [the roadmap](roadmap.md) current.
