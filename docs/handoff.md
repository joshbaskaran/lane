# Lane session handoff

**M8.5 is experimental.** The user authorized real workstation tests and chose rootless pasta first. The privileged service is deferred. See [rootless launch](../README.md#launch-on-a-real-network-experimental) and [recovery](host-recovery.md). No host routes or firewall rules were changed. Use the lab for link-loss testing. Never disconnect host interfaces.

Initially the workstation had one active Wi-Fi uplink and no IPv6 default. Verified an HTTPS request and interface-bound TLS socket, strict refusal on down Ethernet, explicit backup, startup default selection and a disposable Wayland calculator. Concurrent Ethernet, Wi-Fi and Mullvad launches started successfully. With Mullvad active only the tunnel completed HTTPS. Both physical links timed out resolving DNS. After the user disconnected Mullvad, concurrent strict Ethernet and Wi-Fi launches each returned HTTP 200 from https://example.com/ over IPv4. The disposable workstation test counts actual UDP output on both synthetic links during failover, failback and strict WireGuard removal. It does not measure remote delivery. Real tunnel loss, IPv6 egress, socket migration, arbitrary desktop attachment and production leak guarantees remain open.

The optional [VPN accounting helper](vpn-accounting.md) is a design only. No privileged installation or attachment is authorized.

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
| Usage | Opt-in daily interface and GUI launch history, daily alerts, retention and deletion. | `src/history.rs`, `src/ui/device/usage.rs` |
| Desktop setup | Setup and doctor share prerequisite checks. The optional Linux tray retains launch controls between windows. CLI JSON supports doctor, usage, status, networks and applications. | `src/setup.rs`, `src/ui/device/setup.rs`, `src/tray.rs`, `src/cli.rs` |
| Service | Optional unprivileged per-user daemon. Protocol v2 supports status, snapshot and subscription. Both peers check the UID. The GUI falls back to direct scanning and reconnects automatically. | `src/ipc/`, `src/cli.rs`, `packaging/systemd/user/lane.service` |
| Assignment previews | Expand a live app to select a primary, strict blocking, system fallback or one backup. IPv4 and IPv6 predictions use link state and addresses. Drafts survive tab changes within the window. | `src/ui/device/plans.rs`, `src/routing.rs` |
| Rootless launch | Review a closed system app, start without arguments and track the selected interface. CLI accepts absolute executable paths and arguments. | `src/launch.rs`, `src/launch/child.rs`, `src/ui/device/plans/sessions.rs` |
| Routing lab | Streams the fixed CLI checks into the GUI with a summary and expandable details. It never launches selected apps or passes draft identities to the child. | `src/validation.rs`, `src/routing.rs` |

Keep the three data sources separate. Demo preferences, rules and daily totals live in `$XDG_DATA_HOME/lane/demo.sqlite3` or `~/.local/share/lane/demo.sqlite3`. Demo identifiers are fixed array indices. Live inventory stays in memory. Defaults and per-app launch drafts persist in networks.sqlite3. Check connections is a manual local source snapshot, independent of recording. The validator uses synthetic clients, dummy links, paired virtual Ethernet interfaces and isolated resolvers. The separate usage.sqlite3 database holds opt-in real history and daily alerts. The updated daemon can record between windows with Background enabled. Other apps enables sampled TCP attribution independently. Run `python3 -IS tests/accounting.py` after building to verify the daemon with a private test client. GUI launches alone expose private network counters. Never sum private interface measurements with host totals.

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

For the end-to-end failover test run `python3 -IS tests/workstation.py` after building. The development sandbox blocks Unix sockets and netlink. Run the full suite and validator as an ordinary user with those facilities available. Do not use sudo. See the [README](../README.md) for kernel and helper requirements. If isolation fails, report the limitation and stop the affected check.

The GUI was exercised in a temporary Xwayland display at 1200 × 800 and 800 × 550. The lab streamed progress, completed and switched between summary and individual checks. Full keyboard and native Wayland acceptance and remote CI verification remain open.

## What the lab establishes

- `src/validation/clients.rs` authenticates cooperating senders. `transparent.rs` and its submodules use stock Bash in separate launch namespaces. Tests cover descendants, existing sockets, file descriptor reuse, executable change, exit, interrupted policy updates, local delivery and LAN exceptions.
- `src/validation/streams.rs` and its submodules check TCP and UDP delivery across reassignment, strict failure, recovery and changing addresses. DNS tests use fixed queries, glibc, DoT and DoH.
- `src/validation/resolved.rs` runs two private systemd-resolved instances. Varlink lookups verify distinct caches and fresh answers after a crash. No host resolver service is contacted.
- Results apply to the fixed lab. Namespace membership groups launches. Observing a controlled child's socket does not establish exclusive ownership or migrate an already-running desktop application. The discovery daemon stays read-only.

## Boundaries for future work

Keep host networking, firewall rules, cgroups and privileged services untouched without explicit authorization. Production routing needs an independently reviewed privilege boundary, authorization, compatibility checks and documented rollback. A single shared desktop resolver cache, arbitrary long-lived flows and production leak prevention remain unverified. See [architecture](architecture.md) for the exact fixture assumptions and recovery behavior.

## M10 verification

Run `cargo run --locked -- doctor` and `cargo run --locked -- usage --json`. With a Wayland session, Xwayland, xauth, libX11, dbus-run-session, Python D-Bus bindings and GLib available, run `/usr/bin/python3 -I tests/tray.py` after building. The test uses temporary storage, an isolated display and a private session bus. It exercises missing-host fallback and a test StatusNotifierWatcher. Check native desktop menu presentation separately.

## M11 verification

See [local evaluation builds](release.md) and the [defensive review](security.md). Use `python3 -IS tests/cli.py` after building and `cargo test --locked history_workload -- --ignored --nocapture` for the synthetic workload. Recording settings now expand from the Usage toolbar. The private evaluation archive and checksum live under target/preview. No remote CI runs or publication are implied by a local build.

## M12 verification

Use `python3 -IS tests/install.py` after building or `packaging/preview.sh` to verify the unpacked installer. Both use temporary homes. Do not start a second installation over an existing manual or Cargo installation. Updates refresh an already running lane.service pointing at the managed executable and reopen an active tray. The installer never enables a service. Login startup uses an optional XDG autostart entry for tray mode.

The Troubleshoot tab and `lane diagnostics` share a bounded SQLite journal. The supervisor records policy selection, link changes, DNS and helper failures, and observed exits. Discovery and lab events come from the live UI. The workstation fixture uses a disposable data directory to verify policy events, failover order and report redaction. Always keep real diagnostics off unless the desktop user opts in.

## M13 desktop identification

Use `lane identify` for a direct diagnostic snapshot, even with a different daemon build. A read-only workstation check grouped the Firefox service and its helpers, Steam, Path of Exile under Steam ID 238960 (including the Proton process named Main), and Battle.net separately from Agent.exe. Steam used app-steam-appID-INSTANCE.scope. The game image had a read-only zero-offset file mapping. Those patterns are covered by synthetic tests. Process counts change, so check group membership rather than exact counts.

Routing remains isolated. The helper identity test uses the current Lane executable and temporary copies of the system Python interpreter. It requires executable temporary storage. A live process group does not mean Lane rerouted its connections.

The M13 helper now requires an authenticated activation request before configuring dummy links. The controller cannot select a PID, route mark or host path for a saved policy. SQLite changes invalidate the snapshot on the next identity request. The address-return case deliberately skips the preference write to exercise link-only invalidation. The shared fixture tests DNS destinations on ports 53 and 853 independently of the earlier resolver transport suite. The lab does not authorize desktop routing.

The optional system package is staged separately from the desktop preview. Review [system routing](system-routing.md) and run tests/routing_package.py and tests/routing_helper.py with /usr/bin/python3 -IS. Never run the desktop client as root. The helper supports marked traffic and continuous --apps discovery within a 60-second lease. Tests verify outbound packets in a disposable namespace with simulated authorization and scope discovery. The optional foreground guard blocks unclassified desktop app traffic before discovery and reports live scope coverage until the controller stops. The namespace fixture still owns its own synthetic policy tables and classifier.

The live default panel can review and authorize a foreground guard when the optional socket is available. Stop waits for a cleanup acknowledgment. Tests cover missing policy rules, external classifier replacement, interrupted inventory, per-scope conflicts, link disappearance, IPv6 and local traffic. Run the staged package and namespace tests before any controlled deployment. The [controlled workstation trial](system-routing.md#controlled-workstation-trial) verified real Polkit authorization, emergency rollback and temporary three-app IPv4 routing. The [graphical guard trial](system-routing.md#graphical-foreground-guard-trial) subsequently verified operation beyond 60 seconds, timed rollback and confirmed GUI stop. The temporary helper was removed.

The workstation now has the separate system helper, a single-account mode 0600 socket enabled at boot, and one-time guard approval for Wi-Fi and USB Ethernet. The managed preview and running user daemon were updated. The existing login entry starts the tray. A bounded run of the installed tray resumed the guard without interaction in 2.6 seconds and verified cleanup after exit. No logout or reboot was performed. The saved Wi-Fi default and application choices were left untouched. Future tray starts can affect real traffic. Use disposable preferences without a default for UI tests. See [remembered approval](system-routing.md#remembered-approval) for stop and revocation.
