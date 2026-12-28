"""Fixed, disposable shared-desktop fixture. Called inside the Lane lab only."""
import contextlib
import json
import os
import select
import shutil
from pathlib import Path
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time

if (os.getpid() != 1 or len(sys.argv) != 5 or sys.argv[3] not in ('normal', 'disconnect', 'orphan') or sys.argv[2] not in ('4', '6')
        or os.stat('/proc/self/ns/net').st_ino == int(sys.argv[1])
        or socket.if_nameindex() != [(1, 'lo')] or os.getuid() != 0):
    sys.exit('Expected a fresh isolated network namespace')


lane = sys.argv[4]
disconnect = sys.argv[3] != 'normal'
v6 = sys.argv[2] == '6'
family = socket.AF_INET6 if v6 else socket.AF_INET
destination = '2001:db8:3::5' if v6 else '203.0.113.5'
resolvers = ('2001:db8:53::1', '2001:db8:53::2') if v6 else ('203.0.113.53', '203.0.113.54')
table = 'ip6' if v6 else 'ip'
size = 44 if v6 else 24


def ip(*args):
    if args[0] != 'link':
        args = ('-6' if v6 else '-4', *args)
    subprocess.run(['/usr/bin/ip', *args], check=True)


links = ('lab-a', 'lab-b')


def setup():
    global queue
    for mark, name in enumerate(links, 1):
        ip('link', 'add', name, 'type', 'dummy')
        ip('link', 'set', name, 'addrgenmode', 'none')
        ip('link', 'set', name, 'up')
        if v6:
            ip('addr', 'add', f'2001:db8:{mark}::1/128', 'dev', name, 'nodad')
        else:
            ip('addr', 'add', f'192.0.2.{mark}/32', 'dev', name)
        ip('route', 'add', 'default', 'dev', name, 'table', str(100 + mark))
        ip('rule', 'add', 'pref', '90', 'fwmark', str(mark), 'lookup', str(100 + mark))
        ip('rule', 'add', 'pref', '91', 'fwmark', str(mark), 'unreachable')
    ip('route', 'add', 'default', 'dev', links[0])

    # Linux nfnetlink_queue. Only the synthetic IP header and ports are needed.
    queue = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 12)
    queue.settimeout(3)
    queue.bind((0, 0))

    def send(kind, attr, data, ack=False):
        body = struct.pack('!BBH', 0, 0, 42) + struct.pack('=HH', len(data)+4, attr) + data
        body += bytes(-len(body) % 4)
        queue.sendto(struct.pack('=IHHII', len(body)+16, 0x300+kind, 5 if ack else 1, 1, 0)
                     + body, (0, 0))
        if ack:
            result = queue.recv(1024)
            code, = struct.unpack_from('=i', result, 16)
            if code:
                raise OSError(-code, os.strerror(-code))

    send(2, 1, struct.pack('!BBH', 1, 0, family), True)
    send(2, 2, struct.pack('!IB', size, 2), True)
    subprocess.run(['/usr/bin/nft', '-f', '-'], check=True, text=True, input="""
    table FAMILY desktop {
        chain route {
            type route hook output priority mangle; policy accept;
            meta l4proto { tcp, udp } th dport { 53, 853 } queue num 42
            FAMILY daddr DESTINATION meta l4proto { tcp, udp } th dport 9050 queue num 42
        }
        chain source {
            type nat hook postrouting priority srcnat; policy accept;
            FAMILY daddr DESTINATION masquerade
        }
    }
    """.replace("FAMILY", table).replace("DESTINATION", destination))


def snapshot(proto, port):
    # Reject reused ports and shared descriptors. No app-provided names or marks.
    rows = Path('/proc/net/' + proto + ('6' if v6 else '')).read_text().splitlines()[1:]
    inodes = [r.split()[9] for r in rows if int(r.split()[1].split(':')[1], 16) == port]
    if len(inodes) != 1 or inodes[0] == '0':
        return None
    owners = set()
    for proc in Path('/proc').glob('[0-9]*'):
        try:
            stat = (proc/'stat').read_text().rsplit(')', 1)[1].split()
            if stat[0] == 'Z':  # Already exited, cannot own a socket.
                continue
            if not (proc/'ns/net').samefile('/proc/self/ns/net'):
                continue
            exe = (proc/'exe').resolve(strict=True)
            identity = exe.stat()
            start = stat[19]
            for fd in (proc/'fd').iterdir():
                try:
                    link = os.readlink(fd)
                except FileNotFoundError:
                    if proc.name == '1':
                        continue
                    return None
                if link == f'socket:[{inodes[0]}]' and (proc/'exe').samefile(exe):
                    owners.add((proc, start, exe, identity.st_dev, identity.st_ino, inodes[0]))
        except (FileNotFoundError, ProcessLookupError):
            return None
        except PermissionError:
            return None
    return owners.pop() if len(owners) == 1 else None


def owner(proto, port):
    # Reject visible ownership changes during lookup. Two samples cannot
    # prove continuity between packet creation and delivery to the queue.
    first = snapshot(proto, port)
    if first is None or snapshot(proto, port) != first:
        return None
    return first[2]


def receive():
    msg = queue.recv(4096)
    attrs = {}
    offset = 20
    while offset + 4 <= len(msg):
        length, key = struct.unpack_from('=HH', msg, offset)
        if length < 4 or offset + length > len(msg):
            raise ValueError('Malformed lab message')
        attrs[key] = msg[offset+4:offset+length]
        offset += (length+3) & ~3
    header = attrs[10]
    if len(header) != size or (not v6 and header[0] != 0x45):
        raise ValueError('Unexpected lab packet header')
    proto = {17: 'udp', 6: 'tcp'}[header[6 if v6 else 9]]
    source_port, service = struct.unpack('!HH', header[-4:])
    address = socket.inet_ntop(family, header[24:40] if v6 else header[16:20])
    return attrs[1][:4], proto, source_port, service, address


def verdict(default, exceptions, packet=None):
    packet_id, proto, port, service, address = packet or receive()
    # The generic executable tests must never authorize resolver traffic.
    if service != 9050 or address != destination:
        decide(packet_id, None)
        return None
    exe = owner(proto, port)
    mark = exceptions.get(exe, default) if exe else None
    decide(packet_id, mark)
    return exe


def decide(packet_id, mark):
    # NFQA_VERDICT_HDR followed by NFQA_MARK. Unresolved ownership drops.
    data = struct.pack('!I', int(bool(mark))) + packet_id
    data += struct.pack('=HH', 8, 3) + struct.pack('!I', mark or 0)
    # Two separate attributes, unlike configuration messages.
    body = struct.pack('!BBH', 0, 0, 42) + struct.pack('=HH', 12, 2) + data
    queue.sendto(struct.pack('=IHHII', 16+len(body), 0x301, 1, 2, 0) + body, (0, 0))


def counters():
    return {k.strip(): int(v.split()[9]) for line in Path('/proc/net/dev').read_text().splitlines()
            if ':' in line for k, v in [line.split(':')] if k.strip() in links}


bash = Path('/usr/bin/bash')
python = Path('/usr/bin/python3').resolve()
# The only transport is an inherited, non-exec socketpair. This protocol
# accepts neither host interface names nor PIDs, paths, marks or commands.
def restrict(network_admin):
    import ctypes as c
    libc = c.CDLL(None, use_errno=True)
    cap_net_admin = 12
    mask = 1 << cap_net_admin if network_admin else 0

    def check(rc):
        if rc < 0:
            raise OSError(c.get_errno(), os.strerror(c.get_errno()))

    check(libc.prctl(38, 1, 0, 0, 0))  # PR_SET_NO_NEW_PRIVS
    last = int(Path('/proc/sys/kernel/cap_last_cap').read_text())
    for cap in range(last + 1):
        if not mask & (1 << cap):
            check(libc.prctl(24, cap, 0, 0, 0))  # PR_CAPBSET_DROP
    # Linux V3: version, self PID, then two effective/permitted/inheritable triples.
    header = (c.c_uint32 * 2)(0x20080522, 0)
    data = (c.c_uint32 * 6)(mask, mask, 0, 0, 0, 0)
    check(libc.capset(header, data))
    verify_capabilities('self', mask)


def verify_capabilities(pid, mask):
    lines = Path(f'/proc/{pid}/status').read_text().splitlines()
    status = dict(line.split(':', 1) for line in lines)
    for key in ('CapEff', 'CapPrm', 'CapBnd', 'CapInh', 'CapAmb'):
        if int(status[key], 16) != (0 if key in ('CapInh', 'CapAmb') else mask):
            raise RuntimeError('Unexpected capability set: ' + key)
    if int(status['NoNewPrivs']) != 1:
        raise RuntimeError('Privilege restriction failed')


def rollback():
    subprocess.run(['/usr/bin/nft', 'delete', 'table', table, 'desktop'], check=True)
    for mark in ('1', '2'):
        for pref in ('90', '91'):
            ip('rule', 'del', 'pref', pref, 'fwmark', mark)
        ip('route', 'del', 'default', 'table', str(100 + int(mark)))


def verify_blocked():
    before = counters()
    for target in ((destination, 9050), (resolvers[0], 53), (resolvers[1], 853)):
        with socket.socket(family, socket.SOCK_DGRAM) as sender:
            try:
                sender.sendto(b'x', target)
            except PermissionError:
                pass
    if counters() != before:
        raise RuntimeError('Controller loss leaked to the main route')


def verify_rollback():
    before = counters()
    with socket.socket(family, type=socket.SOCK_DGRAM) as probe:
        probe.sendto(b'x', (destination, 9050))
    after = counters()
    if after['lab-a'] != before['lab-a'] + 1 or after['lab-b'] != before['lab-b']:
        raise RuntimeError('Original network did not recover')


# The helper requests fresh inventory from a separate capability-free process.
# Neither process accepts identities or paths from the test controller.
def resolver(pipe):
    restrict(False)
    env = {'XDG_DATA_DIRS': str(root), 'XDG_DATA_HOME': str(root), 'PATH': '/usr/bin'}
    path = root/'lane/networks.sqlite3'
    db = opened = None
    previous = None
    latest = 0
    accepted = None
    while command := pipe.recv(1):
        try:
            stat = path.stat()
            file_id = (stat.st_dev, stat.st_ino)
            if db is None or file_id != opened:
                if db is not None:
                    db.close()
                    db = None
                db = sqlite3.connect(path.as_uri() + '?mode=ro', uri=True, timeout=.05)
                db.execute('PRAGMA trusted_schema=OFF')
                opened = file_id
                previous = None
            version = db.execute('PRAGMA data_version').fetchone()[0]
            if command == b'=':
                pipe.send(b'=' if version == previous else b'?')
                continue
            # A link-only change may legitimately reuse the same saved policy.
            # A different policy body must advance its revision.
            revision, body = db.execute(
                'SELECT revision,body FROM preferences WHERE id=1').fetchone() or (0, None)
            if (type(revision) is not int or revision <= 0 or revision < latest
                    or (revision == latest and body != accepted)):
                previous = version
                pipe.send(b'[]')
                continue
            output = subprocess.run([lane, 'policy', '--json'], timeout=3, env=env,
                                    capture_output=True, check=False)
            if output.returncode or len(output.stdout) > 65536:
                previous = None
                pipe.send(b'[]')
                continue
            report = json.loads(output.stdout)
            if (report['revision'] != revision
                    or db.execute('PRAGMA data_version').fetchone()[0] != version
                    or not os.path.samestat(path.stat(), stat)):
                previous = None
                pipe.send(b'[]')
                continue
            previous = version
            latest, accepted = revision, body
            pipe.send(json.dumps(report['applications'], separators=(',', ':')).encode())
        except (sqlite3.Error, OSError, subprocess.TimeoutExpired):
            previous = None
            pipe.send(b'?' if command == b'=' else b'[]')
    os._exit(0)


def mapped_image(proc, expected):
    if expected is None:
        return True
    try:
        for row in (proc/'maps').read_bytes().splitlines():
            fields = row.split(None, 5)
            if len(fields) == 6 and fields[5] == bytes(expected):
                major, minor = fields[3].split(b':')
                device = os.makedev(int(major, 16), int(minor, 16))
                if (device, int(fields[4])) == image_ids[expected]:
                    return True
    except OSError:
        pass
    return False


def saved_mark(group):
    choice = group['ipv6' if v6 else 'ipv4']
    if not isinstance(choice, dict):
        return None
    for mark, link in enumerate(links, 1):
        if (choice == {'selected': pins[link]}
                and socket.if_nametoindex(link) == pins[link]['index']):
            return mark
    return None


def generation(pid):
    proc = Path('/proc') / str(pid)
    try:
        fields = (proc/'stat').read_text().rsplit(')', 1)[1].split()
        binary = (proc/'exe').stat()
        return fields[19], binary.st_dev, binary.st_ino
    except (OSError, IndexError):
        return None


def refresh():
    # Only publish bindings for processes that survived the entire scan.
    before = {int(p.name): generation(p.name) for p in Path('/proc').glob('[0-9]*')}
    lookup.send(b'?')
    groups = json.loads(lookup.recv(65536))
    bindings = {}
    for group in groups:
        for pid in group['pids']:
            if pid in bindings:
                return {}
            epoch = before.get(pid)
            if epoch is not None and epoch == generation(pid):
                bindings[pid] = (epoch, group)
    return bindings


def application_verdict(bindings):
    packet = receive()
    _, proto, port, service, address = packet
    first = snapshot(proto, port)
    key = None
    if first is not None:
        pid = int(first[0].name)
        epoch = first[1], first[3], first[4]
        binding = bindings.get(pid)
        if bindings and (not binding or binding[0] != epoch):
            # A new child can open the next socket without a policy edit.
            replacement = refresh()
            bindings.clear()
            bindings.update(replacement)
            binding = bindings.get(pid)
        if binding and binding[0] == epoch:
            key = binding[1]['identity']
    # Bind a typed identity to its expected on-disk loader. Do not authorize
    # a different process merely because it displays the same game name.
    for (role, executable, identity), image in zip(fixtures, images, strict=True):
        if (key is not None and key == identity and first[2] == executable
                and first[3:5] == binaries[executable]
                and mapped_image(first[0], image) and snapshot(proto, port) == first):
            mark = saved_mark(binding[1])
            if service in (53, 853):
                if not mark or address != resolvers[mark - 1]:
                    mark = None
            elif service != 9050 or address != destination:
                mark = None
            decide(packet[0], mark)
            return role if mark else b'blocked'
    decide(packet[0], None)
    return b'blocked'


def write_preferences(revision, default, overrides):
    # Disposable controller storage. The privileged helper never opens SQLite.
    directory = root/'lane'
    directory.mkdir(mode=0o700, exist_ok=True)
    path = directory/'networks.sqlite3'
    body = json.dumps([default, overrides]).encode()
    with contextlib.closing(sqlite3.connect(path)) as db, db:
        db.execute('CREATE TABLE IF NOT EXISTS preferences(id INTEGER PRIMARY KEY, revision INTEGER NOT NULL, body BLOB NOT NULL)')
        db.execute('INSERT OR REPLACE INTO preferences VALUES(1,?,?)', (revision, body))
    path.chmod(0o600)


def run_identity_clients():
    a, b = [dict(name=name, index=socket.if_nametoindex(name)) for name in links]
    game = [fixtures[0][2], dict(name='Game', primary=a, policy='Strict')]
    launcher = [fixtures[1][2], dict(name='Launcher', primary=b, policy={'Backup': a})]
    stale = [fixtures[0][2], dict(name='Game', primary=dict(a, index=99999), policy='Fallback')]
    # Expected marks live only in this unprivileged test oracle.
    cases = [
        # Revision, default, exceptions, expected marks, simulated link event.
        (1, b, [game, launcher], [1, 2, 2], None),
        (2, a, [launcher], [1, 2, 1], None),
        (3, b, [stale], [None, 2, 2], None),
        (4, None, [game], [1, None, None], None),
        (5, b, [game, launcher], [1, 1, None], b'v1:address-loss'),
        (5, b, [game, launcher], [1, 2, 2], b'v1:address-return'),
        (5, a, [], [None, None, None], None),  # changed body with an old revision
        (3, a, [], [None, None, None], None),  # stale revision
        (6, a, [game, game], [None, None, None], None),  # invalid snapshot
        (7, b, [], [2, 2, 2], None),  # removed overrides
    ]
    code = f"""import mmap, socket, sys
if sys.argv[1]:
    with open(sys.argv[1], 'rb') as image:
        mapping = mmap.mmap(image.fileno(), 0, flags=mmap.MAP_PRIVATE, prot=mmap.PROT_READ)
print('ready', flush=True)
for line in sys.stdin:
    protocol, address, port = line.split()
    kind = socket.SOCK_DGRAM if protocol == 'UDP' else socket.SOCK_STREAM
    with socket.socket({int(family)}, kind) as s:
        s.setblocking(False)
        s.connect_ex((address, int(port)))
        if kind == socket.SOCK_DGRAM:
            s.send(b'x')
        input()
    print('closed', flush=True)
"""
    with contextlib.ExitStack() as stack:
        children = []
        for (role, loader, _), image in zip(fixtures, images, strict=True):
            proc = stack.enter_context(subprocess.Popen(
                [loader, '-IS', '-c', code, image or ''], stdin=subprocess.PIPE, stdout=subprocess.PIPE))
            stack.callback(proc.kill)
            if proc.stdout.readline() != b'ready\n':
                raise RuntimeError('Identity client unavailable')
            children.append((proc, role))
        for step, (revision, default, rules, expected_marks, event) in enumerate(cases, 1):
            if event:
                request(event)
            if event != b'v1:address-return':
                write_preferences(revision, default, rules)
            if step == 1:
                # First socket populates the cache. A second native client then
                # appears without touching the policy or either interface.
                for _ in range(2):
                    with subprocess.Popen([firefox, '-IS', '-c', code, ''],
                                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as late:
                        try:
                            if late.stdout.readline() != b'ready\n':
                                raise RuntimeError('Late browser client failed')
                            before = counters()
                            late.stdin.write(f'UDP {destination} 9050\n'.encode())
                            late.stdin.flush()
                            request(b'v1:identity', b'firefox')
                            if counters() != {'lab-a':before['lab-a'], 'lab-b':before['lab-b']+1}:
                                raise RuntimeError('New browser process lost its default')
                        finally:
                            late.kill()
            # Exercise both resolver destinations, an unlisted address and
            # ordinary sockets before, during and after a primary outage.
            targets = [(destination, 9050)]
            if step in (1, 5, 6):
                targets += [(host, port) for host in (*resolvers, destination)
                            for port in (53, 853)]
            for address, port in targets:
                for protocol in ('UDP', 'TCP'):
                    for (proc, role), mark in zip(children, expected_marks + [None, None], strict=True):
                        expected = mark
                        if port != 9050 and mark and address != resolvers[mark - 1]:
                            expected = None
                        before = counters()
                        proc.stdin.write(f'{protocol} {address} {port}\n'.encode())
                        proc.stdin.flush()
                        request(b'v1:identity', role if expected else b'blocked')
                        after = counters()
                        if any(after[name]-before[name] != int(i == expected)
                               for i, name in enumerate(links, 1)):
                            raise RuntimeError(('Identity routing', revision, protocol, role,
                                                address, port, before, after))
                        proc.stdin.write(b'close\n')
                        proc.stdin.flush()
                        if proc.stdout.readline() != b'closed\n':
                            raise RuntimeError(('Socket did not close', protocol))
                        if step == len(cases) and protocol == 'TCP':
                            # Keep exited children unreaped until ExitStack cleanup.
                            proc.stdin.close()
                            os.waitid(os.P_PID, proc.pid, os.WEXITED | os.WNOWAIT)


def serve(channel):
    global pins
    restrict(True)
    # Authorize the original child before setup. A copied socket alone cannot
    # activate or keep this lease alive when its controller exits.
    lifetime = select.poll()
    pidfd = os.pidfd_open(controller)
    lifetime.register(pidfd, select.POLLIN)
    lifetime.register(channel, select.POLLIN)
    held = []
    bindings = None
    stopped = False
    channel.setsockopt(socket.SOL_SOCKET, socket.SO_PASSCRED, 1)
    credentials = struct.pack('=iII', controller, os.getuid(), os.getgid())
    expected = [(socket.SOL_SOCKET, socket.SCM_CREDENTIALS, credentials)]
    channel.send(b'authorize')
    active = False
    while True:
        events = dict(lifetime.poll(5000))
        if channel.fileno() in events and pidfd not in events:
            request, ancillary, flags, _ = channel.recvmsg(32, socket.CMSG_SPACE(len(credentials)))
        else:
            request = None
        if not request or pidfd in dict(lifetime.poll(0)):
            if not active:
                raise RuntimeError('Controller exited before authorization')
            # PID 1 keeps the filter in place until namespace teardown.
            queue.close()
            verify_blocked()
            if not events:
                raise RuntimeError('Controller idle timeout')
            return False
        if ancillary != expected or flags & (socket.MSG_TRUNC | socket.MSG_CTRUNC):
            channel.send(b'rejected')
            continue
        if not active:
            if request != b'v1:activate':
                channel.send(b'rejected')
                continue
            verify_capabilities(controller, 0)
            for namespace in ('net', 'user', 'pid'):
                if not Path(f'/proc/{controller}/ns/{namespace}').samefile('/proc/self/ns/' + namespace):
                    raise RuntimeError('Unexpected controller namespace')
            setup()
            pins = {name: dict(name=name, index=socket.if_nametoindex(name)) for name in links}
            active = True
            channel.send(b'ready')
            continue
        reply = b'ok'
        if request == b'v1:rollback' and stopped:
            rollback()
            channel.send(reply)
            return True
        if stopped:
            reply = b'rejected'
        elif request == b'v1:identity' and not held:
            if bindings is not None:
                lookup.send(b'=')
                if lookup.recv(1) != b'=':
                    bindings = None
            if bindings is None:
                bindings = refresh()
            reply = application_verdict(bindings)
        elif request == b'v1:pair' and not held:
            held = [receive(), receive()]
        elif request in (b'v1:first', b'v1:split', b'v1:second'):
            default = 1 if request == b'v1:first' else 2
            overrides = {} if request == b'v1:second' else {bash: 1}
            exe = verdict(default, overrides, held.pop(0) if held else None)
            reply = {None:b'blocked', bash:b'game', python:b'browser',
                     Path(sys.executable).resolve():b'browser'}[exe]
        elif request in (b'v1:address-loss', b'v1:address-return') and not held:
            bindings = None
            address = '2001:db8:2::1/128' if v6 else '192.0.2.2/32'
            if request == b'v1:address-loss':
                ip('addr', 'del', address, 'dev', links[1])
            else:
                ip('addr', 'add', address, 'dev', links[1], *(['nodad'] if v6 else []))
                ip('route', 'replace', 'default', 'dev', links[1], 'table', '102')
        elif request == b'v1:loss' and not held:
            ip('route', 'del', 'default', 'table', '102')
        elif request == b'v1:restore' and not held:
            ip('route', 'add', 'default', 'dev', links[1], 'table', '102')
        elif request == b'v1:stop' and not held:
            queue.close()
            stopped = True
        else:
            reply = b'rejected'
        channel.send(reply)


# Fixed fixture files created by the namespace supervisor, never supplied
# by the controller. Both game clients deliberately share one loader.
scratch = tempfile.TemporaryDirectory(prefix='lane-identity-')
root = Path(scratch.name).resolve()
wine = root/'wine64-preloader'
firefox = root/'firefox'
for exe in (wine, firefox):
    shutil.copy(python, exe)
game_image = root/'steamapps/compatdata/238960/pfx/Game.exe'
launcher_image = root/'drive_c/Battle.net.exe'
other_image = root/'other/Battle.net.exe'
duplicate_id = root/'other/steamapps/compatdata/238960/pfx/Game.exe'
images = [game_image, launcher_image, None, other_image, duplicate_id]
for image in images:
    if image:
        image.parent.mkdir(parents=True)
        image.write_bytes(bytes(4096))
image_ids = {p: (p.stat().st_dev, p.stat().st_ino) for p in images if p}
fixtures = [
    (b'proton', wine, {'Steam': 238960}),
    (b'wine', wine, {'Wine': list(bytes(launcher_image))}),
    (b'firefox', firefox, {'Executable': list(bytes(firefox))}),
    (b'blocked', wine, None),
    (b'blocked', wine, None),
]
binaries = {exe: (exe.stat().st_dev, exe.stat().st_ino) for exe in (wine, firefox)}

server, client = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
server.settimeout(5)
client.settimeout(5)
controller = os.fork()
if controller:
    client.close()
    lookup, worker = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    lookup.settimeout(4)
    scanner = os.fork()
    if not scanner:
        lookup.close()
        server.close()
        resolver(worker)
    worker.close()
    orderly = serve(server)
    lookup.close()
    if os.waitpid(scanner, 0)[1] != 0:
        sys.exit('Identity provider failed')
    server.close()
    _, status = os.waitpid(controller, 0)
    if status != 0 or orderly == disconnect:
        sys.exit('Unexpected controller exit')
    scratch.cleanup()
    sys.exit(0)

server.close()
restrict(False)
if client.recv(32) != b'authorize':
    raise RuntimeError('Helper unavailable')


def request(command, expected=b'ok'):
    client.send(command)
    reply = client.recv(32)
    if expected is not None and reply != expected:
        raise RuntimeError((command, reply))
    return reply


def classify(default, overrides):
    command = b'v1:first' if default == 1 else b'v1:split' if overrides else b'v1:second'
    return {b'game':bash, b'browser':python, b'blocked':None}[request(command, None)]


# The inherited endpoint cannot activate from another PID, and commands
# received before activation must leave the namespace unmodified.
request(b'v1:loss', b'rejected')
other = os.fork()
if not other:
    request(b'v1:activate', b'rejected')
    os._exit(0)
if os.waitpid(other, 0)[1] != 0 or socket.if_nameindex() != [(1, 'lo')]:
    raise RuntimeError('Unauthorized setup')
request(b'v1:activate', b'ready')
request(b'v1:activate', b'rejected')

# Prove administrative route changes are unavailable from the controller.
denied = subprocess.run(['/usr/bin/ip', 'link', 'add', 'forbidden', 'type', 'dummy'],
                        capture_output=True, env={'LC_ALL':'C'})
if denied.returncode == 0 or b'Operation not permitted' not in denied.stderr:
    raise RuntimeError('Could not verify unprivileged controller')
if disconnect:
    if sys.argv[3] == 'orphan':
        # Keep a duplicate endpoint open beyond the lifetime of the authorized
        # process. PID 1 must notice the exit without waiting for socket EOF.
        if os.fork() == 0:
            time.sleep(10)
            os._exit(1)
    client.close()
    os._exit(0)

for invalid in (b'v2:first', b'v1:rollback', b'v1:first\x00', b'v1:split' + b'x'*64):
    request(invalid, b'rejected')


run_identity_clients()

# Both programs are already running when the preference changes. They open
# ordinary sockets on demand and have no knowledge of the classifier.
browser = f"""import socket
while input():
    with socket.socket({int(family)}, socket.SOCK_DGRAM) as s:
        s.sendto(b'x', ('{destination}', 9050))
        input()
"""
game = f'while read -r x; do exec 3<>/dev/udp/{destination}/9050; echo x >&3; read -r x; exec 3>&-; done'
with subprocess.Popen([python, '-IS', '-c', browser], stdin=subprocess.PIPE) as web, \
     subprocess.Popen([bash, '--norc', '-c', game], stdin=subprocess.PIPE) as play:
    try:
        for default in (2, 1, 2):
            for child in (web, play):
                child.stdin.write(b'go\n')
                child.stdin.flush()
            # Hold both packets before either verdict. Verify the independent
            # counter delta for each, regardless of scheduling order.
            pending = {bash: 1, python: default}
            request(b'v1:pair')
            for _ in range(2):
                before = counters()
                actual = classify(default, {bash: 1})
                expected = pending.pop(actual)
                time.sleep(.01)
                after = counters()
                if any(after[n]-before[n] != int(i == expected)
                       for i, n in enumerate(links, 1)):
                    raise RuntimeError(('concurrent', actual, before, after))
            for child in (web, play):
                child.stdin.write(b'close\n')
                child.stdin.flush()
    finally:
        web.kill()
        play.kill()

for proto in ('udp', 'tcp'):
    script = f'exec 3<>/dev/{proto}/{destination}/9050; echo x >&3; read -r x'
    code = f"""import socket
s = socket.socket({int(family)}, type=socket.SOCK_{'DGRAM' if proto == 'udp' else 'STREAM'})
s.setblocking(False)
s.connect_ex(('{destination}', 9050))
if s.type == socket.SOCK_DGRAM: s.send(b'x')
input()
"""
    for exe, args, default, overrides, expected in [
        (python, ['-IS', '-c', code], 2, {bash: 1}, 2),
        (bash, ['--norc', '-c', script], 2, {bash: 1}, 1),
        (bash, ['--norc', '-c', script], 2, {}, 2),
        (python, ['-IS', '-c', code], 2, {}, None),
    ]:
        if expected is None:
            request(b'v1:loss')
        before = counters()
        with subprocess.Popen([exe, *args], stdin=subprocess.PIPE) as child:
            try:
                actual = classify(default, overrides)
                for _ in range(30):
                    after = counters()
                    if expected and after != before:
                        break
                    time.sleep(.002)
                if actual != exe or any(after[n]-before[n] != int(i == expected)
                                        for i,n in enumerate(links, 1)):
                    raise RuntimeError((proto, exe, actual, before, after))
            finally:
                child.kill()

        if expected is None:
            request(b'v1:restore')

# A shared descriptor and two separate sockets bound to the same port
# must both be rejected even when a working default exists.
def rejected(sender):
    before = counters()
    sender.sendto(b'x', (destination, 9050))
    actual = classify(2, {bash: 1})
    if actual is not None or counters() != before:
        raise RuntimeError('Ambiguous socket reached a link')


with socket.socket(family, socket.SOCK_DGRAM) as sender:
    sender.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    sender.bind(('', 0))
    with subprocess.Popen([bash, '--norc', '-c', 'echo ready; read -r x'],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, pass_fds=(sender.fileno(),)) as holder:
        try:
            if holder.stdout.readline() != b'ready\n':
                raise RuntimeError('Descriptor holder failed to start')
            rejected(sender)
        finally:
            holder.kill()
    with socket.socket(family, socket.SOCK_DGRAM) as peer:
        peer.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
        peer.bind(sender.getsockname())
        rejected(sender)
    # The remaining socket must recover once attribution is unique.
    before = counters()
    sender.sendto(b'x', (destination, 9050))
    if classify(2, {}) != python or counters() != {
            'lab-a': before['lab-a'], 'lab-b': before['lab-b'] + 1}:
        raise RuntimeError('Unique owner did not recover')

# Closing the listener must not silently restore the main route.
request(b'v1:stop')
request(b'v1:first', b'rejected')
verify_blocked()
request(b'v1:rollback')
verify_rollback()

os._exit(0)
