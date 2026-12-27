# Lane

Every app, its own connection.

Lane is a Linux desktop prototype built with Rust and GPUI. **This device** shows real Linux data. Routing and per-application traffic remain simulated in the demo. No service or elevated privileges are required.

Run `cargo run --locked -- --demo` from a Wayland or X11 desktop with a current stable Rust toolchain, native build tools, pkg-config and Linux graphics development libraries. Launching without arguments also opens the demo.

## Inspect this device

Run `cargo run --locked -- --live` or choose **This device** in the demo sidebar. Direct live mode skips the demo database entirely. Using the sidebar pauses the demo until you return. Live inventory stays in memory.

- **Networks** shows link status, IPv4 and IPv6 addresses, default route entries when visible, and receive/transmit speeds based on Linux interface counters. Allow two samples for rates and three for graphs. Each graph holds up to 60 sampling intervals, roughly three minutes. Choose **Show internal** to include loopback and common container interfaces.
- **Applications** lists accessible running processes for your user, grouped by executable or recognized application scope. Switch to **Installed** for desktop launchers. Search by name, path or application ID and expand a row to see process IDs.

Default route entries do not guarantee internet connectivity or identify the actual route of an application. Traffic crossing a tunnel may also appear on its underlying interface. Discovery is best effort. Launchers, shared interpreters, games, containers and Wine or Proton applications can be grouped incorrectly or appear separately. No live rules are applied.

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
