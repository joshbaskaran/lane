# Lane evaluation build

Local evaluation only. Licensing and verified leak prevention are unresolved. Do not redistribute or rely on Lane as a VPN kill switch.

Run `./lane --demo` on a Linux desktop to try the simulation. Run `./lane --live` for real inventory or `./lane --tray` for the optional desktop menu. Use `./lane doctor` to check the tools for rootless launches. The binary requires compatible system libraries and graphics drivers.

Read [recovery](docs/host-recovery.md) and [security notes](docs/security.md) before trying real launches. The included user service is an example that assumes a Cargo installation. Nothing runs automatically. Close Lane and quit the optional tray before removing the extracted directory. Any local preferences or recorded history remain under the Lane user data directory.

## Launch on a real network (experimental)

Only launch trusted, closed native applications. Private networking cannot contain work handed to an existing instance. Programs still have access to your files. Strict routing blocks on detected interface loss but cannot guarantee leak prevention or detect a silent VPN outage. Selecting a physical backup can send traffic outside a VPN. Use the disposable routing lab first.
