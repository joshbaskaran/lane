# Delivery plan

Current prototype — Six navigable views, simulated assignments, network availability, live upload and download graphs and session totals work in memory. Application search, combined filters and the details panel are available in demo mode. Network inspection, persistent names, icons and colors, and filterable usage analytics are available. M5 includes SQLite-backed preferences, strict and fallback policies, one priority backup, temporary assignments and up to 90 days of UTC summaries. Custom date ranges, data warnings, longer priority lists and real routing remain open.
- M0 — Workspace, build and project agreements. Networking feasibility remains open.
- M1 — Desktop shell and navigation. Follow up with icons and accessibility.
- M2–M5 — Interactive simulation, assignment, networks, usage, rules and preferences. Verify failure behavior and usability before connecting real controls.
- M6 — Read-only interface discovery, current-user executable grouping, desktop entries and recognized application scopes are available in This device. Broader launcher and game identification and stable identities for enforcement remain open.
- M7 — Per-user read-only daemon, authenticated Unix socket, streaming snapshots, CLI queries, UI fallback and optional systemd user unit implemented. Privileged installation, Polkit authorization and routing operations remain open.
- M8 — Session-only application assignment previews and Routing lab available in This device. Disposable dual-stack UDP policy routing, reassignment, missing routes and recovery verified. Two cooperating processes now pass fresh sockets to a supervisor for credential and executable checks before marking. Launch namespaces now classify unmarked UDP from stock Bash and its descendants with strict blocking and independent dual-stack recovery. Paired veth tests cover new TCP, open TCP and connected UDP during reassignment, strict outage and recovery with stable addresses. Dual-stack source changes, old-source rejection, namespace-local DNS and direct UDP/TCP DNS fallback blocking verified in the lab. Two glibc clients share an isolated DNS stub with verified DoT and DoH upstreams during recovery. Two private systemd-resolved instances verify Varlink IPC, separate caches and restart after failure. Running lab children verified with pidfds and socket cookies across descriptor reuse and process exit. Interrupted route updates retain strict blocking with verified localhost delivery and reversible single-host LAN exceptions. Arbitrary desktop attachment and host enforcement remain open.
- M9 — Real counters and persistent history.
- M10 — Setup, tray and CLI.
- M11 — Security review, performance, CI and release preparation.

Release requires verified leak prevention and a licensing decision.
