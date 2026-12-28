# Lane

Every app, its own connection.

Lane is a Linux desktop prototype built with Rust and GPUI. **This device** shows real Linux data. The live view supports assignment previews. The experimental rootless launcher can route a new process through a selected interface. The demo simulates routing and application traffic. No service or elevated privileges are required.

Run `cargo run --locked -- --demo` from a Wayland or X11 desktop with a current stable Rust toolchain, native build tools, pkg-config and Linux graphics development libraries. Launching without arguments also opens the demo.

## Launch on a real network (experimental)

Read [stop and recovery](docs/host-recovery.md) before testing. Use your ordinary desktop account. Substitute your interface names and an absolute executable path.

```sh
lane launch wlp5s0 -- /usr/bin/curl -I https://example.com/
lane launch enp6s0 --backup wlp5s0 -- /usr/bin/curl -I https://example.com/
lane launch enp6s0 --fallback -- /usr/bin/curl -I https://example.com/
```

Strict requires the selected network and blocks when it disappears. Use Strict for a VPN. A named backup authorizes automatic switching in both directions, including outside a VPN if you choose a physical backup. System fallback only authorizes a unique default selected when starting on fallback. Lane pins interface names and indices at launch. A replacement requires a new launch.

The app stays open during outages. Existing connections may need to reconnect. Lane watches link flags, addresses and helper exits. It cannot detect an unresponsive VPN peer or guarantee leak prevention. Recovery requires a compatible per-link DNS server. Run `python3 -IS tests/workstation.py` after `cargo build --locked` to exercise simultaneous launches, failover and VPN deletion on disposable links.

Requires unprivileged user namespaces, TUN, pasta with outbound interface support, nft, Bubblewrap, systemd-resolved with per-link DNS and a recent Linux kernel. Only ordinary TCP and UDP are supported. The private filter blocks common private network ranges and limits conventional DNS to the selected servers. It does not recognize encrypted DNS in general HTTPS traffic. Lane declines links requiring DNSSEC or DNS over TLS. This is experimental routing for trusted programs, not a security sandbox or a verified VPN kill switch.

Wayland, PipeWire and PulseAudio sockets are shared when available. The private runtime hides session D-Bus, portals and X11. Some desktop programs need their own profile or cannot run this way. Do not use an app that forwards startup to an existing instance. No privileged installation is needed.

### Start a desktop app

Open **This device → Applications → Installed**. Select a closed native application, choose a network, then use **Review real launch**. Check the executable and policy before choosing **Start application**. The GUI runs a matching system desktop executable under /usr/bin without arguments. The CLI supports additional paths and arguments. Flatpak, shared launchers and custom desktop files are preview-only in the GUI.

The **Routing lab** lists active launchers separately from drafts. The network label follows the attached primary or backup and shows Blocked during outages. Attachment does not prove internet access. Save work and close the application normally. **Stop** asks for confirmation before terminating the launch group. Closing Lane leaves launched applications running and a new Lane window cannot recover those controls.

## Inspect this device

Run `cargo run --locked -- --live` or choose **This device** in the demo sidebar. Direct live mode skips the demo database entirely. Using the sidebar pauses the demo until you return. Live inventory stays in memory.

- **Networks** shows link status, IPv4 and IPv6 addresses, default route entries when visible, and receive/transmit speeds based on Linux interface counters. Allow two samples for rates and three for graphs. Each graph holds up to 60 sampling intervals, roughly three minutes. Choose **Show internal** to include loopback and common container interfaces.
- **Usage** saves daily interface byte deltas only when recording is enabled. Recording starts off. Open **Recording settings** to choose 7, 30 or 90 UTC days or delete saved totals. The local database is `$XDG_DATA_HOME/lane/usage.sqlite3` (default `~/.local/share/lane/usage.sqlite3`). Only one window can own history. Tunnel and physical counters overlap.
- **Other apps** independently opts into TCP sampling with iproute2’s `/usr/bin/ss`. Recording must be on. With **Background** also enabled, the updated daemon continues sampling after the window closes. Lane saves daily TCP receive and send deltas by executable basename. Local connections count. UDP, short connections, inaccessible processes and sockets with multiple visible owners are omitted. No endpoint, PID or socket identifiers are saved. The network is unknown.
- **Daily alerts** compares recorded uploads plus downloads for one interface against a preset per UTC day. Alerts appear inside This device. Deleting history removes alerts too. To continue interface recording after closing This device, enable **Background** and run the updated `lane daemon` under the same account and data directory. Both switches default off. Pausing stops both collectors.
- GUI launches report private interface rates in Routing lab. With recording enabled, Usage stores executable basenames and attached interface names. These sampled totals include protocol overhead and may miss short launches and the edges of a switch. CLI launches have no private meter in this view.
- **Applications** lists accessible running processes for your user, grouped by executable or recognized application scope. Switch to **Installed** for desktop launchers. Search by name, path or application ID and expand a row to see process IDs.

Expand a running application and click **Check connections** for a one-time count of connected TCP and UDP sockets by source interface. The snapshot compares each source with the saved primary. A difference can be expected on a backup link. This uses iproute2 ss locally. Unconnected sockets, ambiguous owners and sources without a unique interface match are omitted. Addresses are not saved. A source match does not prove which interface carried a packet.

Run `lane identify` or `lane identify --json` to check current process grouping directly with this build. This does not change the installed service or activate routing. JSON includes local paths and process IDs. Review it before sharing.

Use `lane policy` or `lane policy --json` for a read-only preview of the saved revision, defaults and overrides for running application groups. IPv4 and IPv6 decisions reflect current link availability. Unassigned means no saved choice. Unknown indicates incomplete link information. This command does not apply routes or measure traffic.

Discovery v2 recognizes Steam game launch entries, distinct Wine images, Proton compatibility prefixes and browser helpers in recognized desktop scopes. Update the client and discovery daemon together. These groupings feed the inventory, launch preferences and optional desktop routing sessions. The helper checks process ownership and application scopes separately. Host enforcement is off by default.

Default route entries do not guarantee internet connectivity or identify the actual route of an application. Traffic crossing a tunnel may also appear on its underlying interface. Discovery is best effort. Launchers, shared interpreters, games, containers and Wine or Proton applications can be grouped incorrectly or appear separately. Inspecting the inventory never starts a launch.

## Preview app assignments and check Linux routing

Choose a **Default network** under **This device → Networks** or **Applications**. New Lane launches follow that network in Strict mode. Choosing a network or changing failure behavior for one app creates an exception. Select **Use default** to remove it. **Off** clears the default and keeps exceptions. Without an active routing session these choices affect Lane launches only. During a session, changes also apply to eligible running scopes at the next refresh. With the guard enabled, clearing the default blocks unassigned desktop scopes.

In **This device → Applications**, select a running or installed app and choose a primary interface. Pick Strict, System fallback or one backup interface. The preview compares IPv4 and IPv6 behavior with the primary available or down. It uses link state and addresses, so it cannot prove connectivity or DNS isolation. System fallback requires a single eligible default interface. Missing address families stay blocked on the chosen launch network.

Open **Routing lab** to review, edit or remove drafts. Network cards link back to their drafts. Drafts use the discovered application identity and interface name and index. Lane saves network choices in a private networks.sqlite3 file. Confirmations and session controls stay in memory. Recheck the chosen interface after hardware or network changes. Changes to saved choices can interrupt connections during desktop routing sessions.

Use **Run isolated checks** in Routing lab or run `cargo run --locked -- validate-routing`. The same fixed test runs regardless of your drafts. Two cooperating processes send to the same destination while Lane assigns their new sockets to links. The lab sends UDP packets on disposable dummy links, checks both address families, changes one client's assignment, tests missing routes and a link outage, and checks recovery. Two additional stock Bash processes run in separate network namespaces and exercise ordinary UDP without socket handoff or marks. A separate test keeps TCP and UDP sockets open across two virtual Ethernet paths and checks what arrives during an outage and after recovery. The address-change test checks which source reaches a synthetic DNS server and whether a second resolver is blocked. Two glibc clients share a temporary local DNS stub. The lab verifies encrypted upstream queries over DNS over TLS (DoT) and DNS over HTTPS (DoH), including outage and recovery. Lane does not launch your apps, consult your DNS service or connect to the internet.

Run as an ordinary user. This requires Linux user and network namespaces, IPv6, dummy and virtual Ethernet links, nftables and `ip`, `setpriv` and `bash` with network redirections under `/usr/bin`. The shared resolver check also uses glibc, `/usr/bin/python3` (3.12+ with SSL and `os.setns`) and `/usr/bin/openssl` to create a short-lived test certificate. The dual-uplink check uses a private keyless WireGuard link and two dummy links. The running socket check requires pidfd_getfd permission for Lane’s own Bash children. The private resolver IPC test requires bubblewrap, GNU timeout and a Varlink-capable systemd-resolved at `/usr/lib/systemd/systemd-resolved`. These helpers are only needed for the lab. On a restricted system Lane reports the failed stage. The [architecture notes](docs/architecture.md) describe isolation and remaining coverage gaps.

## Optional discovery service

The live view connects automatically to a service with a read-only discovery API running under your Linux account. Open the connection badge in **This device** for the source, protocol and update count. If the service stops, Lane continues local discovery and retries automatically. The graph starts a new sampling interval when the source changes.

To try the service from a checkout, run `cargo run --locked -- daemon` in one terminal. Leave it running and use another terminal for the following commands.

```sh
cargo run --locked -- status
cargo run --locked -- networks
cargo run --locked -- applications
cargo run --locked -- --live
```

Press Ctrl+C in the first terminal to stop the daemon. The three CLI queries require a running service and exit with status 1 when it is unavailable. The GUI also works on its own. Neither mode changes routing.

### Run in the background with systemd

The optional [user unit](packaging/systemd/user/lane.service) assumes the standard Cargo install location. Adjust its executable path if your Cargo home differs. Stop any manually started daemon before enabling the unit.

```sh
cargo install --locked --path .
install -Dm644 packaging/systemd/user/lane.service ~/.config/systemd/user/lane.service
systemctl --user daemon-reload
systemctl --user enable --now lane.service
lane status
```

Use `systemctl --user restart lane.service` after updating Lane. To stop the service and disable automatic startup, run `systemctl --user disable --now lane.service`. The daemon refuses root privileges. The live inventory stays in memory and is available only to processes running under your user ID.

## Simulate routing

Select Firefox’s network, choose Ethernet, then disconnect Ethernet. Firefox should show Blocked while apps on System default move to Wi-Fi. Reconnect Ethernet and check Usage to see accumulated downloads and uploads. Closing the window resets live counters. Daily history persists separately.

For development, run `git config --local core.hooksPath .githooks` after cloning. See [agent conventions](AGENTS.md), [design](docs/design.md), [product goals](docs/product.md), [architecture](docs/architecture.md) and [roadmap](docs/roadmap.md).

Graphs update every second and show the last minute. Blue downloads rise above the center line and violet uploads extend below it. Each direction scales to its own peak for that graph. Compare numeric rates for absolute speeds. The initial minute is simulated preview data and does not count toward session totals. Open Networks or Applications for taller graphs, or hide live traffic in Settings.

In Applications, search by name and combine a routing filter with a network. Press Enter to inspect the first result, or click an app name in any list. Clear resets search and both filters. Strict apps stay under their assigned network when blocked. Default apps appear under the network they currently use.

The details panel shows the current route, live traffic and session usage split by network. Choose a network to pin the application, or select System default to remove the pin. The panel stays open after reassignment even if the app leaves the filtered list.

Click a network heading in Overview or Networks to inspect its simulated IPv4 address, gateway, DNS, linked applications and session traffic. Rename the network or choose a color and icon. Reset restores the original identity. Personalization is saved locally and never changes host network settings.

Usage ranks networks and applications by total, downloaded or uploaded bytes. The bars and percentages show each row’s share of the selected metric. Click a network and an application to see their intersection. Click either selection again to clear it. Session periods exclude preview data. The live chart shows the last minute. Historical periods use saved daily totals and show stacked download and upload bars for multiple days.

## Saved demo data

Lane stores its demo database at `$XDG_DATA_HOME/lane/demo.sqlite3`, falling back to `~/.local/share/lane/demo.sqlite3`. It remembers sidebar mode, live traffic visibility, network identities and app assignments. Connectivity resets at startup. If storage fails, Lane displays a warning and continues in memory.

Open Rules and select an app to edit its assignment. Selecting a different primary starts in Strict mode. Fallback uses the first connected interface if the primary fails. Priority tries one named backup and blocks if both are unavailable. The primary takes over when it returns. Turn off Remember assignment to remove the saved pin and use the current route only until exit.

History recording starts enabled. Settings lets you pause it, clear saved usage or retain 7, 30 (default) or 90 UTC calendar days including today. Shortening retention removes older data immediately. Clearing does not stop recording or reset live session counters. Only simulated traffic generated while Lane is running counts toward history.

For session continuity, see the [development handoff](docs/handoff.md).

## Setup and CLI

Open **This device → Setup** for dependency checks, the isolated routing lab, installed applications and recording preferences. The checks inspect local files and user identity. They never install packages, start services or change routes.

Run `lane doctor` without a daemon. Exit status 1 means a required component is missing. A successful inventory cannot verify namespace permissions, DNS or connectivity. Run `lane validate-routing` separately. Use `lane usage` for today's recorded UTC byte totals without enabling collection. The query opens the database read-only and returns no rows if it does not exist.

Append `--json` to `doctor`, `usage`, `status`, `networks` or `applications` for scripts. Service queries still require the daemon. Use `lane --version` for the local version.

### Desktop tray

Run `cargo run --locked -- --tray` or `lane --tray` to open This device with a Linux StatusNotifierItem menu. Look for **Tray active** at the top of the window. Closing the window keeps the tray, drafts and launch controls available. Select Networks, Applications, Routing lab, Usage or Setup from the menu to restore the window. **Quit Lane** ends the tray and window. Launched programs and the independently managed daemon continue running.

Tray mode does not start the daemon or enable recording. Closing the view releases its history writer, so recording between windows still requires the daemon and the Background setting. If registration fails, Lane opens a regular live window and reports the reason on stderr. The demo and `--live` keep their usual close behavior.

## Local evaluation builds

See the [defensive review](docs/security.md) and [preview checklist](docs/release.md). Run `packaging/preview.sh` on Linux to build and verify a private evaluation archive. Nothing is published or installed. Public distribution remains gated on licensing and verified leak prevention.

## Personal alpha setup

Build a [local preview](docs/release.md), extract it, then follow the [installer guide](packaging/preview.md#manage-a-personal-installation). From a checkout you can also run `python3 -IS packaging/manage.py install --binary target/release/lane` after a locked release build. Use `update` with the same option for subsequent builds. Login startup is off by default. Run `python3 -IS packaging/manage.py autostart-on` or `autostart-off` to change it. Uninstall with `python3 -IS packaging/manage.py uninstall`. A changed build refreshes the running user daemon and tray automatically. Run updates from your desktop session after finishing Lane launches. Stopped components stay stopped and recording settings are preserved.

### Capture an edge case

Open **This device → Troubleshoot** or select Troubleshoot from the tray. Choose **Enable logging** before reproducing an issue. The timeline shows local UTC events with executable basenames and network names. Use **Issues only** for failures and suggested checks. Refresh updates the timeline and launch prerequisites. Logging is separate from Usage recording and starts off.

Choose **Pause logging**, then **Export redacted JSON**. Lane saves a new private report under `$XDG_DATA_HOME/lane` (normally `~/.local/share/lane`) and shows its path. Review it before sharing. The report includes the Lane version, architecture, prerequisite availability, event categories, relative timing and numbered app and interface aliases. It excludes absolute timestamps, actual app and interface names, arguments, addresses, payloads and raw errors. Activity patterns may still be identifiable. Nothing is uploaded.

The same controls work in a terminal.

```sh
lane diagnostics on
lane diagnostics
lane diagnostics off
lane diagnostics --json
lane diagnostics clear
```

The private `diagnostics.sqlite3` journal retains the most recent 500 events across sessions. Clearing removes the journal entries without changing consent or deleting previously exported files. CLI JSON goes to standard output. Never share the raw database. Events are best effort. A busy database, an abrupt exit or an older running supervisor can leave gaps. Network attachment alone cannot establish connectivity or VPN protection.

## Optional system routing integration

The [separate system package](docs/system-routing.md) is a review build for Polkit-authorized routing sessions. It is never installed by the preview manager. The ordinary desktop app and discovery service stay unprivileged. The experimental --apps mode tracks saved choices and newly discovered application scopes for up to 60 seconds. Testing remains isolated. With the optional socket available, choose **Review guard** under Default network. Choose **Approve for tray startup** for one-time setup and automatic guard sessions at login, or **Start once**. Stop and revoke approval to turn off automatic sessions. The foreground guard blocks unclassified desktop app traffic before discovery and reports live scope coverage until the controller stops. Read the [emergency stop procedure](docs/system-routing.md#emergency-stop) before deployment.
