# Lane

Every app, its own connection.

Lane is a Linux desktop prototype built with Rust and GPUI. **All data and network changes are simulated.** No service or elevated privileges are required.

Run `cargo run --locked -- --demo` from a Wayland or X11 desktop with a current stable Rust toolchain, native build tools, pkg-config and Linux graphics development libraries. Launching without arguments also opens the demo.

Select Firefox’s network, choose Ethernet, then disconnect Ethernet. Firefox should show Blocked while apps on System default move to Wi-Fi. Reconnect Ethernet and check Usage to see accumulated downloads. Closing the window clears the session.

For development, run `git config --local core.hooksPath .githooks` after cloning. See [agent conventions](AGENTS.md), [design](docs/design.md), [product goals](docs/product.md), [architecture](docs/architecture.md) and [roadmap](docs/roadmap.md).
