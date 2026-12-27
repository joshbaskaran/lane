# Optional VPN accounting helper

**Design for review only.** No helper, system unit, kernel probe or privilege grant ships with this proposal. The current interface totals remain usable without it.

## Measurement contract

An exact measurement answers one narrow question. For a supported tunnel, how many additional IP bytes were used to carry successfully matched inner IP datagrams in each direction? Count at layer 3, once per datagram. Include the outer IP and transport headers, tunnel framing, padding and authentication tag. Exclude link headers, radio and Ethernet retransmissions, and unrelated traffic. This is device-wide tunnel accounting. It cannot establish a user's bill or divide a shared tunnel among apps.

| Component | Measurement |
| --- | --- |
| Inner data | Sum of original IP lengths for the matched datagrams, before tunnel padding |
| Outer data | Sum of complete outer IP lengths carrying those same datagrams |
| Data overhead | Outer data minus inner data, computed separately for receive and transmit |
| Control | Separately identified handshake and keepalive IP bytes |
| Unmatched | Drops, rejected packets, incomplete batches and unknown encapsulations |

Report data overhead and control separately. A combined amount requires both classes to be complete and disjoint. Example for a supported IPv4 data packet with 1,200 inner bytes, a 20-byte outer header, 8 UDP bytes and 32 tunnel bytes, without padding, gives 1,260 outer bytes and 60 bytes overhead. A separate 60-byte keepalive changes control to 60 without increasing data overhead. These are test vectors only. Never use fixed per-packet constants as live measurements.

## Proposed architecture

1. Start with a single reviewed Linux kernel WireGuard implementation and one tunnel per authorized session. Detect the actual driver and supported kernel instrumentation before enabling accounting. A Mullvad interface name alone establishes nothing. Userspace VPNs, multihop, obfuscation and unrecognized implementations remain unsupported until independently validated.
2. Prefer a provider or kernel export that supplies paired lengths and counts at the tunnel transformation boundary. If unavailable, evaluate a fixed, signed, version-specific tracing implementation in a disposable VM. The initial research gate is proving access to both lengths for the same transformation, including in-place buffer changes. An independent device counter, peer transfer statistic or timing correlation cannot pass this gate.
3. Capture only lengths, direction, class and an ephemeral correlation identifier internal to the kernel. Attribute the pair to the same network namespace, tunnel instance, peer generation and transformation. Commit data only after successful encapsulation or authenticated decapsulation. Use completion time for both lengths. A pending pair crossing a time boundary must never be split between intervals. Keep no payload, endpoint, key material, application identity or packet trace. Never query a VPN configuration dump.
4. Normalize segmentation, aggregation and fragmentation to actual layer-3 datagrams or invalidate the interval. Require a validated mapping from each inner datagram to its complete outer representation. Unsupported offloads, unbounded state, lost events, unmatched data, counter resets, sequence gaps, hook detachment or negative differences make the affected direction unavailable. Never clamp, interpolate or silently join across a gap.
5. Emit cumulative 64-bit counters per direction with a boot-scoped opaque tunnel generation, monotonic timestamp, sequence, coverage flags and loss counts. A bounded kernel map accumulates whole pairs atomically. The reader needs a consistent snapshot across CPUs and an explicit discontinuity marker. Close the epoch on interface deletion, replacement, peer changes or helper restart. The first snapshot establishes a baseline. A new epoch cannot reuse a previous baseline.

## Privilege and IPC boundary

- A separately packaged administrator-owned service would load only a fixed measurement implementation. Review minimum capabilities on each supported kernel. Reject a deployment requiring broad permanent privileges. Keep the loader short-lived and drop setup privileges before serving counters. No arbitrary program paths, probe definitions, shell commands, device changes, routing, resolver or firewall controls.
- Proposed local transport is a root-owned Unix socket with peer credential checks on both ends. Limit access to an explicitly authorized desktop user and tunnel through a reviewed Polkit action. Revoke access on logout and policy changes. Shared tunnel counters may reveal other users' activity. Default to denial on multi-user systems without explicit administrator approval.
- The only client operations would be version negotiation, opening an authorized aggregate stream and closing it. Use bounded frames, timeouts, per-user quotas and a fixed schema. A request cannot specify arbitrary PIDs, namespaces, map handles or file paths. Expose opaque identifiers and aggregate counters only. Retain no disk history in the helper.
- The existing unprivileged Lane daemon would validate sequence, generation, coverage and arithmetic. Store verified intervals separately from interface usage, only with explicit recording consent. Background collection requires the background switch too. If coverage is partial, label the period incomplete and show verified durations. Never add overhead again to physical totals or allowance alerts.

## Review and acceptance gates

| Gate | Required evidence before release |
| --- | --- |
| Correctness | Two isolated peers, deterministic IPv4 and IPv6 traffic, independent packet-length counters at both boundaries and exact equality per direction. Include zero traffic, padding edges, keepalives, rekeys and simultaneous unrelated physical traffic. |
| Completeness | Exercise loss, replay rejection, MTU changes, fragmentation, segmentation offloads, roaming, concurrent peers and queue overflow. Each case must match ground truth or explicitly invalidate the affected interval. |
| Isolation | Deny unauthorized UIDs, stale grants and invalid frames. Confirm no keys, packet contents, endpoints or process metadata reach the client, logs or database. |
| Lifecycle | Test suspend, clock changes, service crashes, tunnel replacement, concurrent readers and user logout. Confirm a new baseline after every discontinuity. |
| Recovery | Stop the reader and unload only helper-owned instrumentation. Verify VPN operation, routes, firewall and DNS are unchanged. Disable or remove the optional package without touching Lane's existing history. |

Implementation requires a separate review of the instrumentation, privileges and privacy model. Any workstation installation or attachment requires explicit authorization. Until the gates pass, display **VPN overhead unavailable** and continue showing tunnel and network totals independently.
