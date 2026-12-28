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

## Discovery service and protocol v2

The current daemon runs as the desktop user. It binds an abstract Linux Unix stream socket named `lane.discovery.<uid>` in the local network namespace. Both endpoints check the kernel-provided peer UID before exchanging data. This trusts processes running as that user. It does not authorize privileged operations. The daemon rejects root and mismatched real and effective UIDs.

Each connection starts with one request. Messages use a four-byte big-endian length followed by UTF-8 JSON. Requests are limited to 1 KiB and responses to 8 MiB. The server replies with protocol version, release and uptime. A mismatched version ends the exchange before inventory is sent.

| Operation | After the status reply |
| --- | --- |
| Status | Close the connection |
| Snapshot | Return one inventory snapshot and close |
| Subscribe | Stream snapshots until disconnect |

At most 16 connections are served concurrently. The scanner sleeps when idle and shares each encoded snapshot across subscribers. Each client has a single pending slot, so slow readers can miss samples without blocking other windows. Reads and writes have eight-second socket timeouts. The GUI uses a dedicated reader thread and a bounded async-channel so GPUI never waits on socket I/O. It falls back to direct discovery on error and retries on the next scan. The UI discards rate baselines when changing sources because elapsed times use different monotonic origins.

Application and network discovery failures travel independently. Executable identities preserve Linux filename bytes. Snapshots include current-user application IDs, paths, process IDs, link addresses and interface counters. The service never opens the demo database or applies assignments.

## Isolated routing validation

Run `cargo run --locked -- validate-routing` as an ordinary Linux user with iproute2 at `/usr/bin/ip`, unprivileged user and network namespaces, dummy links and IPv6 support. Lane uses the nix sched feature to unshare both namespaces before any network configuration, verifies the namespace changed and checks that only loopback exists. Unsupported environments stop with an error. No host links or user-selected endpoints are accepted.

The test creates two disconnected dummy links. Four cooperating UDP clients set socket marks that select policy rules. Strict and priority rules terminate with unreachable after exhausting their tables. Fallback permits the main table. The test compares source addresses and transmit counters with the shared policy model, exercises per-client reassignment and rollback, removes IPv6 routes, drops a link and restores it. The namespace and routes disappear on process exit, including early failures. Interrupting the check requires no host route cleanup.

These checks validate new marked sockets only. Production needs trusted process attribution, existing socket handling, TCP, DNS, LAN and localhost checks, failure recovery and explicit authorization before host enforcement.

### Two-process fixture

Two direct children of the single-threaded validator run the same executable. Each hands a fresh UDP socket to the parent over a private Unix stream (SCM_RIGHTS). The parent checks kernel sender credentials (SO_PASSCRED) against the specific unreaped child and compares the executable device and inode with its own running image. Waiting to reap until teardown prevents PID reuse during the exchange. A different sender, including a descendant, fails the check. A missing executable or closed channel stops validation. No process names or desktop labels enter the decision.

The parent sets SO_MARK before acknowledging the socket. Each child connects and sends to the same target in turn. The parent checks the shared socket's source address and the expected link's TX counter. The selected child moves A → B → A while its peer stays on B. Closing the channels stops the workers.

This requires trusted fixture code. Credentials identify the sender at handoff and cannot establish who created or later uses a descriptor. Executable sampling cannot prevent subsequent exec or a client changing its own mark. The separate launch fixture below removes the handoff requirement.

### Transparent routing at launch

After the marked tests, Lane creates two fresh network namespaces inside the disposable user namespace. Each has its own dummy links A and B. Lane retains namespace descriptors and uses setns only on these descriptors. Each launch runs stock Bash via setpriv with an empty environment, an empty capability bounding set and no new privileges. The shell performs ordinary /dev/udp writes. It receives no route selection, marks or Lane socket protocol. A subshell exercises inheritance.

The launch namespace defines the application group. This keeps identical executables independent without trusting labels or looking up PIDs. For each family a rule selects table 103, followed by a terminal unreachable rule and then a working main default on B. Lane changes only the selected namespace's table through A, B, missing and A. Each probe requires a successful write and one TX increment on the chosen link alone, or a failed write and no increments when blocked. The peer stays on B and the other address family stays on A.

Closing the input pipes ends the shells. Process exit releases the anonymous namespaces and dummy links. No persistent mounts, host routes, cgroups or firewall changes are involved. This tests new sockets created inside a launch group. It cannot classify an existing desktop process, separate a helper from its group, or contain a socket passed from elsewhere. Real network connectivity and DNS remain untested.

### Open sockets and TCP delivery

For each address family the validator creates a fresh pair of anonymous network namespaces with two virtual Ethernet pairs. It moves only newly created peer links via a descriptor for the receiver namespace. Closing the sockets and descriptors and exiting releases both namespaces. No host cleanup is required.

Stable loopback addresses, permanent neighbor entries and explicit routes in both directions let the endpoints retain their addresses across paths. The lab verifies received bytes and transmit counters on A and then B using the same TCP stream and connected UDP socket. It also opens a fresh TCP connection on B.

The validator brings B down and withdraws the client policy route. A terminal unreachable rule protects the working main route on A. A new TCP connect and an existing UDP send must return network unreachable. The TCP write must succeed locally while the receiver sees no bytes for 350 ms and A transmits no packets. After restoring routes via A, the receiver must obtain the queued byte within four seconds. Both sockets must work again and a new TCP handshake must complete.

These results cover a short outage with explicit route withdrawal and stable addresses. They do not establish behavior after an address or NAT change, long retransmission timeouts, or link loss before policy updates. The socket checks run in the validator independently of the Bash launch fixture.

### Source changes and DNS isolation

A fresh pair of disposable namespaces per address family uses only numeric documentation addresses and loopback. Synthetic listeners on port 53 exchange a fixed A query for `lane.test` and an NXDOMAIN reply over UDP and length-prefixed TCP. No DNS configuration, mounts or host services change. Closing the sockets and releasing the namespaces removes the listeners and routes.

The alternate resolver must answer through the main table before the terminal unreachable rule is installed. The rule then prevents fallback both with and without a selected route. The validator checks client errors and the alternate listener queues. During upstream loss, a loopback resolver still answers while a listener at the same loopback address in the other namespace stays idle.

Before switching routes, the lab explicitly rejects the old source while that address is still assigned. The existing UDP send fails and the old TCP receiver gets no queued query during bounded checks before and after recovery. Fresh sockets use the new source as observed by the server. The lab removes the old address, withdraws and restores the selected route, and repeats the exchange.

This tests an explicit lab policy. Changing the preferred source alone does not guarantee that existing sockets stop sending. Applications may need to reconnect. Direct port 53 checks do not establish isolation for system resolver IPC, shared caches, encrypted DNS or a desktop application's resolver selection.

### Shared resolver and encrypted DNS

The validator embeds a Python 3.12+ test helper so the Cargo executable can use the system TLS implementation and glibc without shipping certificate keys or adding TLS dependencies to the desktop app. The helper starts in the disposable receiver namespace, binds listeners on TCP 853 and 443, then joins the lab client namespace via the supervisor's open namespace descriptor. The listening sockets retain their original namespace.

Two fresh Python clients call glibc getaddrinfo for `lane.test.` in sequence. Each uses a temporary chroot containing only a DNS-only NSS configuration and a resolv.conf pointing to the same loopback stub at 127.0.0.53. The chroot keeps host resolver files and filesystem service sockets out of the lookup. The stub forwards one query over DoT and the next over HTTPS with HTTP/1.1 POST. Both use a fixed A record and numeric upstream addresses over each IP family.

- During route withdrawal both transports must fail with network unreachable. The stub sends SERVFAIL and each client must report a temporary resolution failure.
- With the selected route restored, the receiver checks the expected source and request bytes. The client verifies the ephemeral certificate against the name `resolver.test`, rejects a mismatched name and checks the DNS reply. Both glibc clients must receive 192.0.2.42.
- Both phases reject connections to the alternate upstream. The validator also checks the synthetic direct DNS listeners for unintended plaintext traffic.

The interpreter runs in isolated mode with an empty environment. OpenSSL generates a one-day test certificate and key in a private temporary directory under /tmp. Normal exit removes the directory. A forced termination can leave that directory behind. Process exit releases the namespace-local listeners. No host trust store, DNS settings or services change.

This exercises glibc's DNS path to a shared test stub within one routing group. The stub is recreated for recovery. Host systemd-resolved IPC, persistent caches, concurrent groups with different policies, browser resolver choices and HTTP/3 remain untested. The routing policy limits upstream reachability by address and does not identify encrypted DNS within arbitrary HTTPS traffic.

### Resolver IPC and cache boundaries

The final resolver check runs two concurrent bubblewrap sandboxes under the disposable lab user namespace. Each gets isolated networking, processes, hostname, IPC and mount trees, read-only /usr and private tmpfs configuration and runtime directories. The embedded fixture verifies the mounts and empty network before configuring one dummy link. It starts the installed systemd-resolved binary directly with namespace-local capabilities and a loopback-only synthetic upstream. No units are installed or started through systemd.

Both groups ask ResolveHostname over Varlink for the same test name with different answers. Each first lookup must reach its own upstream exactly once and the next IPC client must hit the local cache. Killing that child must leave the socket unavailable. Restarting it must obtain a changed answer and then cache it. The timeout and PID namespace limit worker lifetimes. Exiting destroys the mounts and releases the sockets. This validates separate caches by construction. It does not partition a single desktop resolver cache or exercise D-Bus.

### Already-open socket identity

After two stock Bash clients open UDP sockets, the validator obtains pidfds for its own unreaped children. It temporarily duplicates only the fixed test descriptor using pidfd_getfd, checks its inode against the launch namespace's UDP table and records SO_COOKIE. The duplicate is dropped without reading traffic or changing the socket. The direct rustix dependency supplies safe Linux wrappers for these operations. The same socket survives route changes and blocking, while replacing the descriptor or exiting invalidates the observation. The validator pins the executable file and verifies its device and inode. When Bash replaces itself with `/usr/bin/cat` while preserving the socket, the cookie stays the same and the previous observation becomes invalid. Restricted kernels can deny pidfd_getfd. The lab reports that error and never relaxes host restrictions.

This is a point-in-time observation of a known launch group. It cannot establish exclusive ownership of a shared socket, authorize a desktop process by PID or move an existing socket into another namespace.

### Interrupted updates and local access

The lab kills a disposable shell controller after it withdraws both policy routes, with terminal unreachable rules already installed. The selected Bash group must remain blocked despite usable main-table defaults. A second group continues to send. The selected group retains IPv4 and IPv6 loopback delivery. A temporary destination rule permits one synthetic LAN address while an adjacent address stays blocked. Removing the rule must restore blocking before the supervisor restores normal routes. Closing the clients and namespace handles removes the policy. This models controller loss during a specific update and does not require a privileged service.

For the isolated milestone, namespace membership supplies launch classification and policy routing supplies link selection. A single user ID cannot distinguish these launches. Host cgroup placement is outside the lab, and kernel BPF attachment would require additional privileges on the development machine. Packet filtering alone cannot establish which same-user process owns a shared socket. No production enforcement backend has been selected.

### Rootless workstation backend

A foreground supervisor starts an unshare namespace owner and attaches pasta to its PID. Each helper binds outbound sockets by interface and disables gateway mapping and automatic port forwarding. The supervisor samples link identity, addresses and helper status every 400 ms. It removes the previous helper before attaching the preferred available pinned interface. A stable DNS alias maps to one compatible per-link server. No compatible resolver means no reattachment. DNS changes alone do not trigger refresh. This samples link state and cannot detect a silent tunnel outage or eliminate races with device changes.

Before installing any rules the guest checks for one-entry non-host user and group mappings, a changed network namespace inode and a private lane0 tap. nft reads a fixed default-drop output filter with parsed numeric DNS addresses. The lab applies the same filter to an isolated dummy and checks both families. Bubblewrap creates private PID, IPC, user and mount namespaces, restores the desktop UID and GID, drops capabilities and supplies private resolver files from anonymous memory. The application can access user files. Sharing desktop sockets and files does not prevent an application delegating work to host processes.

This backend uses rootless helpers already available on the development machine. The privileged service and Polkit installer are deferred. See [recovery](host-recovery.md) and [launch limitations](../README.md#launch-on-a-real-network-experimental).

### M9 accounting

The live Usage view owns a single writer lock and a separate SQLite database. Recording defaults off. A worker commits changed daily totals, preferences, retention and alert settings in order. Closing the view drains the queue. While This device is closed, the user daemon checks the recording and background flags under the same lock every three seconds. A GUI opening increments a database generation. The daemon resets its baseline after contention or a generation change. This can miss bytes at handoff but prevents double counting. A delta belongs to the UTC day of its ending sample. Reducing retention prunes old rows immediately. Alerts use recorded receive plus transmit bytes by interface name and reset at UTC midnight.

Device readings exclude internal interfaces. Missing counters, a changed index, a reset or a feed switch establish a new baseline. The supervisor reads lane0 from the guest namespace owner's procfs network table and reports cumulative bytes over its private GUI channel. Each attachment starts a new counter generation. History records the executable basename and link name. Launch totals include descendants, protocol traffic and attempted sends. Short launches or traffic near a transition can be missed.

Physical, tunnel and guest counters measure different layers. Device totals include traffic without a known app. Subtracting guest bytes cannot reliably identify unattributed bytes or encryption overhead. Lane shows these measurements separately and does not infer an exact residual.

Outside application accounting defaults off independently of recording and background mode. One pending scan per collector uses numeric, established TCP statistics from iproute2. Socket diagnostics contain addresses transiently. Lane discards endpoints and matches one reported owner against the current UID, executable inode and procfs descriptor link. It differences bytes_received and bytes_sent for stable socket cookies, inodes, PIDs and executable identities before grouping by executable basename. Only aggregate bytes and basenames enter history. A kernel send counter can include retransmissions. Processes sharing a basename are grouped. Socket handoffs between samples or invisible owners can make attribution incomplete. These observations must never authorize routing changes.

An asynchronous scan is consumed on the following tick. Incomplete scans are discarded on pause, clear and ownership change. Daily attribution uses the consumption day. A launch forwarder is excluded by its known executable names. External TCP rows have no inferred interface and do not count toward alerts.

## Usage rendering

The ordered history index supports date and interface ranges. The live view caches one aggregate for the selected UTC period, dropping it when counters, retention or baselines change and checking the date at every lookup. Each group initially renders its top ten rows, with more available in batches of twenty. Bar lengths compare combined traffic within a group. Blue indicates received bytes and violet indicates sent bytes.

Run `cargo test --locked history_workload -- --ignored --nocapture` to time twenty repeated summaries and eight alerts on a synthetic 90-day history of 500 apps. This includes the initial aggregation and subsequent cache hits. It excludes database and rendering time. The manual test deliberately avoids machine-dependent timing thresholds.

## M13 shared desktop experiment

The validator creates a second private network and PID namespace inside the disposable lab. Two stock executables use the same fixed destination on each address family without application marks, socket handoff or individual launch namespaces. A fixed nftables output queue copies only 24 IPv4 or 44 IPv6 header bytes for the test destination. The controller checks two snapshots of the local port, socket inode, PID, process start time and executable identity, drops unknown ownership and returns a routing mark. Separate routing tables have terminal unreachable rules. Device TX counters verify the default, exception, exception removal, unavailable route and rollback. Two processes queue packets concurrently across default changes. The fixture rejects shared descriptors and duplicate port bindings, verifies recovery after ambiguity clears and checks controller loss before rollback. The outer timeout bounds the experiment.

This is a fixture for fresh TCP and UDP sockets, not a privileged service. Never deploy the fixture on a host. Port reuse, exec races, shared sockets, concurrent flows, IPv6 extension headers, inherited descriptors, Steam/Proton identity, DNS brokers and VPN interactions need independent handling. A production implementation needs stable kernel socket identity, per-user authorization and a reviewed recovery path. No GUI setting is sent to a privileged process.

## Runtime identity in discovery v2

Steam desktop entries with a single numeric launch target and explicit app-steam-gameid-N or app-steam-appN-INSTANCE scopes share the Steam ID. Plain app-steam-N scopes may contain an instance number. Wine loaders are identified by one distinct executable .exe file mapping or read-only PE header at offset zero. A matching Steam compatdata prefix links a Proton image to the game. Conflicts or missing evidence decline this inference. Wine mapping reads are bounded to 4 MiB. Neither command lines nor process environments are read. Browser helpers in recognized desktop scopes and instance services inherit the desktop identity unless independently installed. This is inventory evidence only. The new Steam and Wine identity variants require matching discovery client and daemon versions.

### M13 shared DNS destination checks

The disposable fixture intercepts TCP and UDP ports 53 and 853 in each address family. It permits only the resolver address associated with the verified app’s selected interface. The test sends synthetic datagrams and TCP connection attempts to both resolver addresses and a third, unlisted address. It checks per-interface transmit counters before, during and after address loss. Closing the queue also blocks these ports. The helper reads only the fixed IP header and ports.

This validates destination selection, not DNS answers, TLS or QUIC sessions. The earlier isolated resolver tests cover answers and encrypted transport separately. Applications using the system resolver can delegate queries to another process. Attributing those queries and handling arbitrary DNS over HTTPS on shared port 443 remain open for the desktop.
