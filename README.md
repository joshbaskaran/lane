# Lane

Every app, its own connection.

Lane is a Linux desktop prototype built with Rust and GPUI. **All data and network changes are simulated.** No service or elevated privileges are required.

Run `cargo run --locked -- --demo` from a Wayland or X11 desktop with a current stable Rust toolchain, native build tools, pkg-config and Linux graphics development libraries. Launching without arguments also opens the demo.

Select Firefox’s network, choose Ethernet, then disconnect Ethernet. Firefox should show Blocked while apps on System default move to Wi-Fi. Reconnect Ethernet and check Usage to see accumulated downloads and uploads. Closing the window clears the session.

For development, run `git config --local core.hooksPath .githooks` after cloning. See [agent conventions](AGENTS.md), [design](docs/design.md), [product goals](docs/product.md), [architecture](docs/architecture.md) and [roadmap](docs/roadmap.md).

Graphs update every second and show the last minute. Blue downloads rise above the center line and violet uploads extend below it. Each direction scales to its own peak for that graph. Compare numeric rates for absolute speeds. The initial minute is simulated preview data and does not count toward session totals. Open Networks or Applications for taller graphs, or hide live traffic in Settings.

In Applications, search by name and combine a routing filter with a network. Press Enter to inspect the first result, or click an app name in any list. Clear resets search and both filters. Strict apps stay under their assigned network when blocked. Default apps appear under the network they currently use.

The details panel shows the current route, live traffic and session usage split by network. Choose a network to pin the application, or select System default to remove the pin. The panel stays open after reassignment even if the app leaves the filtered list.

Click a network heading in Overview or Networks to inspect its simulated IPv4 address, gateway, DNS, linked applications and session traffic. Rename the network or choose a color and icon. Reset restores the original identity. Personalization lasts until Lane closes and never changes host settings.

Usage ranks networks and applications by total, downloaded or uploaded bytes. The bars and percentages show each row’s share of the selected metric. Click a network and an application to see their intersection. Click either selection again to clear it. Totals cover the selected period since launch, excluding preview data. The live chart always shows the last minute for the selected traffic.
