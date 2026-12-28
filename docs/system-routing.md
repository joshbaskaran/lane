# System routing helper · integration preview

This optional, separate package is for review. Nothing in the regular preview installer deploys it. Do not give the desktop app sudo rights, file capabilities or a passwordless Polkit rule.

## Emergency stop

On a machine with the reviewed system package installed, an administrator can use:

```sh
sudo systemctl start lane-routing-rollback.service
systemctl is-active lane-routing.socket lane-routing.service
ip -4 rule show
ip -6 rule show
ip -4 route show table all
ip -6 route show table all
sudo nft list tables
```

Starting the rollback unit stops both the socket and its worker before retrying cleanup. Expect both to be inactive. Check against the original routes and rules, including tables 31940 and 31942, priorities 31940–31943 and protocol 199. The rollback action never flushes a table, touches DNS or disconnects links. It deletes the journaled lane_apps_ table before removing exact rule and route specifications from the private journal. If cleanup fails, keep the socket stopped, retain /run/lane-routing/lease.json and inspect the system journal. Do not delete the journal or flush unrelated routes. Reboot clears these nonpersistent kernel entries. Staging alone does not enable the socket. If enabled for login, disable lane-routing.socket as well to prevent activation after a reboot.

## Foreground desktop guard

In an isolated test system with the reviewed package, check `lane policy` and set a default before requesting `lane routing-session --guard IFACE [SECOND_IFACE]`. Include every selected interface. A separate administrator prompt authorizes continuous updates until the foreground controller exits. Ctrl+C requests cleanup by closing the connection. There is no automatic restart or boot enrollment. Verify recovery above if the controller or service fails.

In the live desktop view, choose **Review guard** under Default network. The optional system socket must be available. The review includes the saved default, overrides and named backups. It requires a default and at most two distinct links. System fallback cannot guarantee a known output interface. Choose strict routing or a named backup first. **Start once** requests approval for this session. **Approve for tray startup** asks an administrator to remember these interfaces for the current account. The UI itself stays unprivileged.

### Remembered approval

After the optional helper and socket are installed, use the review panel or run `lane routing-session --remember IFACE [SECOND_IFACE]` as the desktop user. This replaces the account’s approval without editing app choices or starting a session. Enable the preview's tray at login separately. On each `--tray` launch, including a managed tray restart, Lane waits up to 90 seconds for the saved default with its expected interface index and a gateway. It requests only available approved links. A missing default, changed index, unsaved policy, unsupported fallback or unapproved choice can prevent startup. Lane never falls back to an interactive prompt during resume. Ordinary `--live` windows do not start the guard automatically.

Approval covers interface **names**, not a specific Wi-Fi network or physical device. The root-owned file at `/var/lib/lane-routing/UID.json` contains no credentials. Other local accounts can read the selected names if they know the UID. Every resume checks the peer, its active local Polkit status and the administrator-approved list. Any program with access to the socket running as that active account may request the same limited operation. Clear approvals before reusing a UID. One-time sessions and changes to the approved list still require administrator authorization.

Choose **Stop guard** to pause until a later tray start. After cleanup choose **Revoke approval** or run `lane routing-session --revoke` to disable future automatic sessions. If the helper is unavailable, an administrator can stop it with the emergency unit and remove only the affected UID’s approval file. Disabling the socket alone retains approvals. Remove them before uninstalling. A workstation using the optional single-account socket should restrict it to the selected account with mode 0600. The socket can be enabled at boot without starting enforcement before login.

**Stop guard** requests cleanup at the next inventory poll. Wait for confirmation. A session owned by another controller must be stopped there. Closing a window can leave a tray process running. Use the emergency stop above if the UI cannot confirm cleanup.

After approval, the helper installs a catch-all rule for the requesting user's systemd app.slice before asking for the first inventory. Until a verified scope has an assignment, the guard drops its external TCP and UDP, including the first packet. Unassigned, conflicting and unsupported descendants stay blocked. A missing or unapproved interface, unresolved choice or conflict blocks the affected scope while valid assignments continue. If the entire inventory is unavailable the guard blocks external app traffic until a fresh scan succeeds. Replacing an interface requires a fresh session. Changes take effect at refresh. A postrouting check drops packets carrying a Lane guard mark if they leave through another interface, including after policy rule loss. A new process sharing an already assigned scope inherits its choice immediately.

The boundary is the cgroup of the socket. Background workers inside app.slice are covered too. Services outside the slice, local destinations, shared resolvers, other protocols and traffic before guard installation are outside this protection. A controller timeout, lost connection or fatal helper failure triggers rollback and ordinary routing resumes. This is not an always-on VPN kill switch.

The default network panel reads a root-owned aggregate heartbeat at /run/lane-routing-status/current. It contains the user ID, guard and recovery flags and counts of assigned scopes, scopes without a usable assignment and unsupported processes. The latter count includes processes outside app.slice. Other local users can read these totals. The UI flags reports older than seven seconds. Before refreshing the report, the helper checks nftables chain names, rule counts and rule handles. Removal or recreation of a rule ends the session. These checks cannot detect every in-place edit or confirm packet delivery.

## Temporary sessions

A single foreground client can request at most two gateway interfaces for 60 seconds. In marked-only mode slot one uses mark 0x4c410001 and slot two uses 0x4c410002. Rules match the requesting UID as well as the mark. The local routing table remains first. Each slot has a terminal unreachable rule for each address family, including a missing family. Losing the client socket or original process triggers cleanup. systemd runs the same idempotent cleanup after worker failure. Starting a second session while one is active is unsupported.

Review `lane policy` first. In an isolated system with the optional package, `lane routing-session --apps IFACE [SECOND_IFACE]` requests a separate administrator prompt. Include all links selected by saved choices. With neither flag, ordinary sockets remain unchanged.

After authorization the helper requests a fresh inventory, then polls about every two seconds within the original 60-second lease. Each response is a complete snapshot of up to 512 records under 32 KiB. Each record contains a PID, start ticks, assignment mode (0 unassigned, 1 default, 2 override) and two interface indices (zero blocks that family for assigned apps). The client supplies intent. The helper checks process ownership, start time and user systemd app scope on every response. It rejects conflicting choices within a scope and unsupported overrides. Background processes outside supported scopes skip defaults. Every process sharing a matched scope can be affected, including later children. This does not prove executable identity.

Both application modes require /usr/bin/nft and cgroup v2 socket matching. The output hook checks socket UID and scope for unmarked unicast TCP and UDP. Route relookup can lose the UID, so local policy rules use random session marks without a UID selector. Other mark users could collide. Masquerade corrects the outbound source. Existing connections can break and conntrack translations can outlive cleanup. Test with fresh connections. In temporary mode, new scopes can send traffic over ordinary routes before discovery. Changed assignments replace the classifier rules in one nftables transaction. An empty snapshot clears the classifier while discovery continues. Invalid responses, conflicts, lost clients and out-of-session links end the lease and restore ordinary routing. Gateway changes require a fresh session. No refresh extends authorization. Shared resolver traffic, inbound replies, VPN protection and live socket migration are not covered. This is an isolated integration preview only.

Existing policy routing, VPNs, firewall mark users, namespace containers and route manager races require separate compatibility review. Reserve the marks, priorities, tables and protocol exclusively. Preflight cannot prevent a concurrent administrator from changing them.

## Packaging and verification

Run `make -C packaging/routing stage DESTDIR=/absolute/empty/staging-directory` as a regular user. Review the package tree before any separate system installation. Requires Linux 6.5+ with SO_PEERPIDFD, modern iproute2 JSON support, systemd, Polkit with an active desktop agent, and /usr/bin/python3. The system package must own all files as root. Its sysusers entry defines the lane-routing group. Membership allows requests. Fresh administrator authentication is required except for resuming or revoking the active local account’s saved approval. No user-supplied shell, route table, UID, mark or gateway is accepted. The system helper executes only fixed system utilities. The unprivileged client command is `lane routing-session IFACE [SECOND_IFACE]`.

Run `/usr/bin/python3 -IS tests/routing_package.py` for staged unit verification and `/usr/bin/python3 -IS tests/routing_helper.py` for disposable kernel tests. The latter maps only namespace root, checks that root clients are rejected, then simulates eligibility and Polkit responses. It does not exercise a real desktop prompt, SELinux policy or system service startup. The controlled trial below used a temporary single-user socket. Permanent group-based deployment remains unverified. Before removing a deployed package, stop and verify recovery as above, disable any locally enabled socket, remove only package-owned files and reload systemd.

Run `/usr/bin/python3 -IS tests/desktop_scopes.py` after a debug build as the logged-in user for a read-only comparison of the running inventory with kernel ownership, start ticks and cgroup inodes. It reports aggregate coverage and shared scopes without printing process paths. It does not activate the service or test packet delivery.

## Controlled workstation trial

On 2026-12-28 the trial used build ddc4f8f, real Polkit prompts, temporary systemd units and an owner-only socket. A marked-only session installed the expected policy rules before the emergency unit stopped the worker and socket. The client lost its acknowledgment as expected during forced termination. Independent checks confirmed inactive units, no lease journal and matching IPv4 and IPv6 routes, policy rules and nftables table names.

A short-lived test controller used Lane's policy inventory and the v3 helper protocol to select three distinct desktop scopes without writing preferences. Firefox used Wi-Fi. Steam and Path of Exile used USB Ethernet, which was already the system default. The first sample caught no game traffic. In the repeat the last classifier sample counted 22 Firefox, 706 Steam and 469 Path of Exile packets. Separate counter-only postrouting rules counted 22 Wi-Fi and 1,173 USB Ethernet packets carrying the expected marks and zero wrong-interface matches. The observer started after classification and the counters were sampled separately. These figures do not measure packet loss. NAT counters alone miss established flows.

Both temporary sessions confirmed cleanup. The supervisor compared network state with the baseline and removed the trial files. Follow-up checks found no remaining units, actions or helper paths. All three saved choices still followed the Wi-Fi default. No host guard, graphical controller, reverse assignment, IPv6 uplink, DNS isolation, link outage or remote delivery was tested here.

## Graphical foreground guard trial

On 2026-12-28 the release GUI ran on a private Xwayland display with a disposable preferences database. The trial used the workstation network, real Polkit authorization and a temporary owner-only socket. Wi-Fi was the profile default, with Steam and Path of Exile assigned to USB Ethernet. The guard stayed active past the temporary session limit. At 94 seconds the helper reported 13 assigned scopes, zero unassigned scopes and 62 unsupported processes. The three application classifiers counted 18 Firefox, 40 Steam and 1,961 game packets. The independent observer counted 313 Wi-Fi and 2,000 USB Ethernet packets across all marked scopes with zero observed wrong-interface matches. The counters have different start times and coverage.

The safety supervisor stopped the first active trial at 99 seconds. Monitoring updates stalled during the run, though the user reported no connectivity problems. The GUI correctly lacked a cleanup acknowledgment after the forced stop. A separate run clicked **Stop guard** locally after ten seconds. The GUI confirmed cleanup and the journal was gone at twelve seconds, before the safety timeout. Both runs restored baseline routes, rules and firewall table names. Temporary components were removed and saved preferences remained unchanged.

These trials did not verify uninterrupted remote delivery, DNS isolation, IPv6 uplinks, VPN coexistence or an actual uplink failure. For future trials keep an independent local rollback deadline even when remote monitoring is available.
