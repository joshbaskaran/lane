# Architecture

Start with one Rust 2024 workspace package. Extract libraries when needed. GPUI renders the desktop, gpui_platform provides Linux windowing and gpui-component supplies controls. Keep the demo model independent of rendering.

Ship one Cargo executable with embedded resources and standard system libraries. The unprivileged UI and CLI will share a versioned, length-prefixed Unix socket protocol. Authenticate peer credentials and authorize each operation. Polkit setup will install a root-owned service copy for systemd. Check version compatibility on reconnect.

## Feasibility gates

In disposable namespaces, evaluate cgroups v2, eBPF, policy routing and nftables. Verify already-open sockets, shared DNS resolvers, IPv6, interface loss, daemon crashes and recovery before promising strict mode. Process migration alone cannot guarantee rerouting existing sockets. Keep real enforcement unavailable until tests pass.

Aggregate byte counters locally in SQLite off the UI thread. Separate one-second visible refresh from background collection and minute history buckets.
