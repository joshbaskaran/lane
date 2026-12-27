# Lane evaluation build

Local evaluation only. Licensing and verified leak prevention are unresolved. Do not redistribute or rely on Lane as a VPN kill switch.

Run `./lane --demo` on a Linux desktop to try the simulation. Run `./lane --live` for real inventory or `./lane --tray` for the optional desktop menu. Use `./lane doctor` to check the tools for rootless launches. The binary requires compatible system libraries and graphics drivers.

Read [recovery](docs/host-recovery.md) and [security notes](docs/security.md) before trying real launches. The included user service is an example that assumes a Cargo installation. Nothing runs automatically. Close Lane and quit the optional tray before removing the extracted directory. Any local preferences or recorded history remain under the Lane user data directory.

## Launch on a real network (experimental)

Only launch trusted, closed native applications. Private networking cannot contain work handed to an existing instance. Programs still have access to your files. Strict routing blocks on detected interface loss but cannot guarantee leak prevention or detect a silent VPN outage. Selecting a physical backup can send traffic outside a VPN. Use the disposable routing lab first.

## Manage a personal installation

Use a trusted local build only. From this extracted directory run `python3 -IS manage.py install`. This installs the executable in `~/.local/bin` and a desktop launcher. Choose `python3 -IS manage.py autostart-on` to start the tray at login and `autostart-off` to disable it. Run `python3 -IS manage.py update` from a new trusted preview in your desktop session. Finish managed launches first. On Linux with Python 3.9+ and pidfd support, a changed build restarts the active lane.service user daemon and relaunches the running --tray process from this installation. Closed components stay closed. Reopen standalone --live windows manually. If refresh fails after installation, check the reported error and retry the update. If the tray exited, start ~/.local/bin/lane --tray. Updates never download code. The version check executes the supplied binary.

Quit Lane before `python3 -IS manage.py uninstall`. This removes the managed files, including login startup, and preserves local data. The manager refuses conflicting or edited files. Keep the same HOME and XDG directories for all operations. An existing Cargo installation and any independently installed user service remain separate. Use the absolute installed path if another Lane appears earlier on PATH.

## Capture an edge case

In This device → Troubleshoot, enable logging, reproduce the issue, pause logging and export redacted JSON. The private rolling log stores 500 events including local times, interface names and executable basenames. The report replaces names with numbers and uses relative times. Review it before sharing. Nothing is uploaded. Clear log leaves exported files and recording preferences unchanged. Use `./lane diagnostics --json` to print the same report in a terminal.
