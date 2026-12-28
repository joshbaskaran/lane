# Workstation testing and recovery

If the optional desktop guard is active, use **Networks → Stop guard** in the owning Lane instance. After confirmation choose **Revoke approval** to prevent resumption at the next tray startup. If Lane cannot confirm cleanup, follow the [system helper emergency stop](system-routing.md#emergency-stop). A managed tray restart can resume a saved approval.

Start with a single disposable application. Keep the discovery service unprivileged and leave existing applications open. Record the active interfaces and default routes before testing. Never bring a host link down to simulate loss. Use the isolated validator for that scenario.

## Stop an application test

1. Close the test application or interrupt its foreground command with Ctrl+C. Stop only the launch you started. Do not kill all processes by name.
2. For a GUI launch, use **This device → Routing lab → Stop → Confirm stop** only after saving your work. This terminates the launch group. Closing Lane itself leaves the application running.
3. If it stops responding, identify the exact launch in the process tree and terminate that launch. Confirm the application and its private networking helpers exited before reopening it normally.
4. Check `ip -brief link`, `ip -4 route show default` and `ip -6 route show default` against the baseline. Verify that unrelated applications still have their previous connectivity. If they differ, pause testing and investigate. Do not flush routing tables, firewall state or DNS caches.

## Scope

The first test must not install a service, change host forwarding, modify host routes or firewall rules, or replace resolver files. Any future persistent backend needs its own tested, resource-specific rollback and uninstall procedure before installation. Stopping the read-only discovery service is never a routing recovery step.

## Rootless backend

The foreground supervisor replaces pasta on link changes. A blocked app can resume automatically. To prevent recovery, stop the launch itself. Its helper and application share the foreground process group unless the program starts its own session. If Ctrl+C is ineffective, use a separate terminal to inspect `ps -eo pid,pgid,comm`. Only after confirming the group contains exclusively this launch, use `kill -TERM -- -<PGID>` with its actual numeric group ID. Never target the desktop session or shell group. Check again for any remaining application processes. A single-instance application may have handed work to an unrelated instance. Close it normally if necessary.

The interface, nft table and resolver mounts live inside the launch namespaces and disappear when their last holders exit. There is no root service to uninstall. The application retains ordinary user file access, so any application settings or files it created persist. For normal network access, reopen the program outside Lane.

## M13 shared desktop lab

Run only through Lane’s isolated validator. Each address family gets a new network and PID namespace inside the lab. On success the fixture deletes its own nftables table, routing rules and table routes, then confirms a fresh socket uses the original synthetic route. On failure, exiting the namespace init process terminates both synthetic clients and releases the namespace. No host cleanup commands are needed. The saved GUI preferences have no authority over the workstation. Use **Off** for the default and **Remove draft** for each remaining exception to clear them.

The shared lab helper has no installed unit or public socket. The namespace init process holds only CAP_NET_ADMIN in the disposable user namespace. On controller disconnect it closes the listener, checks that the test packet cannot leave, and exits without removing the protective rule early. Normal rollback is an explicit final step after the queue closes. A timeout or helper failure ends the PID namespace. Never install this fixture as a system service.

The helper watches the authorized controller with a pidfd. An inherited socket cannot keep the lab active after that controller exits. On loss Lane verifies that the queue has stopped forwarding and then lets the disposable namespace tear down. A rejected policy refresh leaves no authorized bindings until a valid snapshot restores them.

## Optional system package

The separate [system helper recovery guide](system-routing.md#emergency-stop) covers emergency stop, verification and uninstall. The regular Lane preview and discovery daemon do not install this service.
