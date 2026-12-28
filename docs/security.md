# M11 defensive review

Lane is an experimental desktop router for trusted programs. It is unsuitable as a VPN kill switch or an application sandbox. This review covers the current implementation and regression checks. It is not an independent security certification.

| Boundary | Current controls | Remaining limits |
| --- | --- | --- |
| Local data | The GUI creates a user-owned directory with mode 0700. Writable opens restrict database and lock files to 0600, including older files. Lane rejects shared writable directories, linked files and foreign owners. SQLite opens with trusted schema disabled. The usage CLI opens read-only. | Trust the user account and parent directories. Other programs running as the same user can access these files. Backups may outlive retention. |
| Discovery | The local socket checks peer credentials and protocol version, bounds frames and limits subscribers. No launch or routing request is available through this API. | Same-user clients can see inventory. JSON output can contain local addresses and executable paths. Review before sharing. |
| Recording | Real recording, background collection and external TCP accounting have separate controls. Socket identifiers and endpoints stay out of SQLite. | Names and usage totals are private data. Process attribution is observational and must never authorize a network change. |
| Launch | The GUI checks the system executable and asks for confirmation. Launches use private network namespaces, per-link DNS, a guest output filter and pinned uplinks. | Programs retain user file access and some desktop sockets. Delegated work, silent tunnel failures and transitions are outside the leak guarantee. A physical backup can leave a VPN. |
| Desktop integration | Tray commands navigate or quit. Closing the view releases the history writer. Discovery and the tray use ordinary desktop privileges. | Desktop session peers are trusted. Quitting Lane leaves launches and the optional daemon running. |

See [host recovery](host-recovery.md) before launch tests. For a storage error, close Lane and its daemon, back up the data directory privately, and check ownership and permissions before retrying. Do not run Lane under sudo. Pause recording before clearing history to keep it empty.

Release review requires checking the pinned dependency set, rerunning the isolated routing and accounting tests, documenting any gaps in coverage, and resolving the gates in the [roadmap](roadmap.md). Never include real usage databases, process lists, host addresses or user settings in a release bundle.

## Personal alpha diagnostics

Diagnostics has independent consent. The rolling SQLite journal uses the same private file policy as usage history. It stores UTC seconds, event categories, executable basenames and link names. It never ingests stdout, stderr, argument lists or traffic contents. A database trigger bounds the journal to 500 rows. Dropping a log entry is preferable to failing a launch.

The JSON export uses a closed set of event categories and report-local aliases. It includes relative timing, version, architecture and static setup checks. Timing and event patterns can still be sensitive. The GUI creates owner-only files without overwriting an existing report. Exports are independent of journal deletion and uninstallation. CLI output redirection uses the shell's permissions.

## M13 helper boundary

Only the isolated validator starts the shared network helper. The controller and helper use a private Unix seqpacket pair. Per-message kernel credentials must match the original controller PID, UID and GID. The helper accepts fixed fixture operations only. Unknown versions, oversized messages, invalid state transitions and a second process using the same endpoint are tested. Both processes set no-new-privileges and verify capability sets before starting. Only the helper keeps network administration in the disposable user namespace. It opens the packet queue after the split.

The original test policy uses two fixed executable paths. The additional identity test is described below. Steam scope names, mapped image paths and desktop metadata remain untrusted inventory hints. The helper accepts only decisions from the isolated resolver for its fixed lab identities and pinned links. A host backend still requires independent authorization, stable kernel socket ownership, a reviewed policy format, and crash recovery outside the fixture.

### M13 identity fixture

For the identity test a separate process drops all Linux capabilities before invoking the same build’s read-only policy preview in the disposable PID namespace. Only the helper requests inventory over a private socketpair. It resolves the independently observed socket owner to one typed identity and rechecks ownership, loader device/inode and the expected file-backed image before deciding. The controller sends no PID or identity. The lab uses fixed synthetic keys and temporary Python stand-ins with private read-only image mappings. Duplicate names and duplicated Steam IDs in other directories must be rejected. These checks do not establish provenance for arbitrary games or prevent all exec and mapping races. No host policy or real application list enters this test.

The unprivileged resolver reads a synthetic networks.sqlite3 in temporary storage. It rejects malformed snapshots and revisions older than the latest accepted revision in this run. The helper checks the selected link name and kernel index against the original two dummy interfaces. Unassigned, unknown and blocked outcomes all drop in this fixture. The resolver checks SQLite data_version and file identity on the next identity request. It refreshes after a commit, file replacement, new socket owner or simulated address change. A changed body at an already accepted revision is rejected. Each snapshot binds PID, process start time and executable device and inode. Every verdict still checks live socket and image ownership. An invalid refresh clears prior bindings. This does not provide a production policy channel or durable rollback protection.

Before creating helper links or firewall rules, the lab requires activation from the original controller with matching kernel credentials, shared PID, network and user namespaces, no capabilities and no-new-privileges. A pidfd monitors the controller independently of socket lifetime. This inherited authority is specific to the disposable test and does not grant desktop users system privileges. A host service would still need an external administrator authorization mechanism.

## Optional system routing package

The integration preview under packaging/routing is separate from the namespace classifier. Its root-owned system unit has only CAP_NET_ADMIN in its capability bounding set. A group-restricted systemd socket provides kernel peer credentials and a peer pidfd. Each request passes the caller PID, start time and UID to pkcheck with an auth_admin action. The helper rechecks the process lifetime, socket and gateway plan after authorization. No desktop process is elevated. The system socket is inactive unless separately installed and started. See [scope and recovery](system-routing.md).
