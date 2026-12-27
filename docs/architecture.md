# Architecture

Start with one Rust 2024 workspace package. Extract libraries when needed. GPUI renders the desktop, gpui_platform provides Linux windowing and gpui-component supplies controls. Keep the demo model independent of rendering.

Ship one Cargo executable with embedded resources and standard system libraries. The unprivileged UI and CLI share a versioned, length-prefixed Unix socket protocol. Authenticate peer credentials and authorize each operation. Polkit setup will install a root-owned service copy for systemd. Check version compatibility on reconnect.

## Feasibility gates

In disposable namespaces, evaluate cgroups v2, eBPF, policy routing and nftables. Verify already-open sockets, shared DNS resolvers, IPv6, interface loss, daemon crashes and recovery before promising strict mode. Process migration alone cannot guarantee rerouting existing sockets. Keep real enforcement unavailable until tests pass.

Aggregate byte counters locally in SQLite off the UI thread. Separate one-second visible refresh from background collection and minute history buckets.

## Demo storage

The demo opens its own SQLite database before starting GPUI. Bundled rusqlite supplies transactional updates without a separately installed SQLite runtime. Serde and serde_json encode typed settings in one validated snapshot. The database uses fixed demo application and network indices, independent of editable labels. Preserve their order or migrate the database before changing these identifiers.

A worker serializes updates, accumulates each completed simulated second into UTC daily counters and drains pending changes on normal shutdown. The UI uses a bounded daily cache for filtering. A future real service needs separate storage with stable application and connection identities.

## Read-only Linux discovery

The service and direct discovery use a common scanner with a three-second delay between scans. The nix crate provides safe access to getifaddrs and the current UID. Sysfs supplies interface metadata and byte counters, including a link-only fallback if address enumeration is denied. Procfs provides visible default routes. Rate calculations use monotonic time and discard intervals across counter resets or interface replacement.

The process inventory reads current-user executable links and cgroup metadata. It matches visible XDG desktop launchers and recognizes some systemd application scopes and Flatpak IDs. It does not execute launcher commands, collect process command lines or persist the inventory. Desktop labels, paths, PIDs and scope names are display hints only. Future routing requires verified ownership and identity in the service.

## Discovery service and protocol v1

The current daemon runs as the desktop user. It binds an abstract Linux Unix stream socket named `lane.discovery.<uid>` in the local network namespace. Both endpoints check the kernel-provided peer UID before exchanging data. This trusts processes running as that user. It does not authorize privileged operations. The daemon rejects root and mismatched real and effective UIDs.

Each connection starts with one request. Messages use a four-byte big-endian length followed by UTF-8 JSON. Requests are limited to 1 KiB and responses to 8 MiB. The server replies with protocol version, release and uptime. A mismatched version ends the exchange before inventory is sent.

| Operation | After the status reply |
| --- | --- |
| Status | Close the connection |
| Snapshot | Return one inventory snapshot and close |
| Subscribe | Stream snapshots until disconnect |

At most 16 connections are served concurrently. The scanner sleeps when idle and shares each encoded snapshot across subscribers. Each client has a single pending slot, so slow readers can miss samples without blocking other windows. Reads and writes have eight-second socket timeouts. The GUI uses a dedicated reader thread and a bounded async-channel so GPUI never waits on socket I/O. It falls back to direct discovery on error and retries on the next scan. The UI discards rate baselines when changing sources because elapsed times use different monotonic origins.

Application and network discovery failures travel independently. Executable identities preserve Linux filename bytes. Snapshots include current-user application IDs, paths, process IDs, link addresses and interface counters. The service never opens the demo database or applies assignments.
