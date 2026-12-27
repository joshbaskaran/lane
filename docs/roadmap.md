# Delivery plan

Current prototype — Six navigable views, simulated assignments, network availability, live upload and download graphs and session totals work in memory. Application search, combined filters and the details panel are available in demo mode. Network inspection, persistent names, icons and colors, and filterable usage analytics are available. M5 includes SQLite-backed preferences, strict and fallback policies, one priority backup, temporary assignments and up to 90 days of UTC summaries. Custom date ranges, data warnings, longer priority lists and real routing remain open.
- M0 — Workspace, build and project agreements. Networking feasibility remains open.
- M1 — Desktop shell and navigation. Follow up with icons and accessibility.
- M2–M5 — Interactive simulation, assignment, networks, usage, rules and preferences. Verify failure behavior and usability before connecting real controls.
- M6 — Read-only interface discovery, current-user executable grouping, desktop entries and recognized application scopes are available in This device. Broader launcher and game identification and stable identities for enforcement remain open.
- M7 — Per-user read-only daemon, authenticated Unix socket, streaming snapshots, CLI queries, UI fallback and optional systemd user unit implemented. Privileged installation, Polkit authorization and routing operations remain open.
- M8 — **Isolated scope complete.** This device supports session-only assignment previews and a streaming Routing lab. The [isolated checks](architecture.md#isolated-routing-validation) cover process and socket identity, independent application policies, dual-stack TCP and UDP, failures, scoped LAN access, DNS transports and resolver caches. Attaching arbitrary desktop apps, privileged setup and host enforcement remain open outside this scope.
- M8.5 — Experimental rootless workstation launches available from the CLI and through explicit confirmation for installed native apps in This device. The GUI reports live primary, backup and blocked states separately from drafts and supports confirmed stop. Verified concurrent Ethernet and Wi-Fi HTTPS with Mullvad disconnected, Mullvad HTTPS with the VPN active, explicit backup, default selection, refusal of a down primary and private dual-stack packet filtering. Privileged installation deferred. The isolated lab covers two simultaneous dummy uplinks, backup selection, failback and keyless WireGuard deletion and replacement. Rootless launches now switch to a named backup and back without restarting the app. Socket migration and production leak guarantees remain open.
- M9 — Opt-in interface history in This device uses daily SQLite totals with 7, 30 or 90 days of retention. Application attribution and allowance warnings remain open.
- M10 — Setup, tray and CLI.
- M11 — Security review, performance, CI and release preparation.

Release requires verified leak prevention and a licensing decision.
