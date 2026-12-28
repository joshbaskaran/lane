"""Socket-activated Lane routing service. Run only from the system unit."""
import collections
import fcntl
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import secrets
import select
import socket
import stat
import struct
import subprocess
import sys
import time

STATE = Path('/run/lane-routing')
STATUS = Path('/run/lane-routing-status')
APPROVALS = Path('/var/lib/lane-routing')
ACTION = 'org.lane.routing.lease'
REMEMBER = 'org.lane.routing.remember'
RESUME = 'org.lane.routing.resume'
ENV = {'PATH': '/usr/bin', 'LC_ALL': 'C'}
FAMILIES = ('-4', '-6')
SLOTS = ((31940, '0x4c410001'), (31942, '0x4c410002'))
PROTO = '199'
SESSION_MS = 60_000


def ip(*args, read=False):
    cmd = ['/usr/bin/ip', *(['-j', '-N'] if read else []), *args]
    result = subprocess.run(cmd, env=ENV, capture_output=True, timeout=3, check=True)
    return json.loads(result.stdout) if read else None


def validate(names):
    if not isinstance(names, list) or not 1 <= len(names) <= len(SLOTS):
        raise ValueError('Expected one or two links')
    for name in names:
        if (not isinstance(name, str) or not re.fullmatch(r'[a-zA-Z0-9][a-zA-Z0-9_.-]{0,14}', name)
                or name == 'lo'):
            raise ValueError('Invalid link name')
    if len(set(names)) != len(names):
        raise ValueError('Duplicate link')


def plan(uid, names):
    validate(names)
    indices = {name: socket.if_nametoindex(name) for name in names}
    rows = []
    for family in FAMILIES:
        rules = ip(family, 'rule', 'show', read=True)
        routes = ip(family, 'route', 'show', 'table', 'all', read=True)
        standard = {(0, '255'), (32766, '254'), (32767, '253')}
        if any((r.get('priority'), str(r.get('table'))) not in standard or 'fwmark' in r
               for r in rules):
            raise ValueError('Custom policy routing is already active')
        for name, (table, mark) in zip(names, SLOTS):
            if any(str(r.get('table')) == str(table) for r in routes + rules):
                raise ValueError('Routing table in use')
            defaults = [r for r in routes if r.get('dst') == 'default' and r.get('dev') == name
                        and str(r.get('table', 254)) == '254']
            if len(defaults) > 1:
                raise ValueError('Ambiguous default')
            gateway = None
            if defaults:
                route = defaults[0]
                address = ipaddress.ip_address(route.get('gateway', ''))
                if (address.version != int(family[1]) or address.is_multicast or address.is_unspecified
                        or address.is_loopback or 'linkdown' in route.get('flags', [])):
                    raise ValueError('Unsupported gateway')
                gateway = str(address)
            rows.append([family, table, mark, name, indices[name], gateway])
    if any(not any(row[3] == name and row[5] for row in rows) for name in names):
        raise ValueError('No eligible gateway')
    return {'uid': uid, 'rows': rows}


def operations(lease):
    uid = lease['uid']
    for family, table, mark, name, index, gateway in lease['rows']:
        match = ['fwmark', mark, 'uidrange', f'{uid}-{uid}']
        if 'classifier' in lease:
            # Route-hook relookup can lose the socket UID. nft checks skuid
            # before assigning a fresh private mark to locally generated traffic.
            match = match[:2] + ['iif', 'lo']
        # Terminal rejection is installed even for an unavailable address family.
        yield family, 'rule', ['pref', str(table+1), *match, 'unreachable', 'protocol', PROTO]
        if gateway:
            yield family, 'route', ['default', 'via', gateway, 'dev', name, 'onlink',
                                    'table', str(table), 'proto', PROTO]
            yield family, 'rule', ['pref', str(table), *match, 'lookup', str(table), 'protocol', PROTO]


def check_indices(lease):
    for _, _, _, name, index, _ in lease['rows']:
        if socket.if_nametoindex(name) != index:
            raise ValueError('Link changed')


def app_path(uid, group):
    prefix = f'user.slice/user-{uid}.slice/user@{uid}.service/app.slice/'
    if not group.startswith(prefix):
        return None
    unit = group[len(prefix):].split('/')[0]
    if not re.fullmatch(r'app-(?:[A-Za-z0-9_.@:-]|\\x[0-9a-f]{2})+\.(scope|service)', unit):
        return None
    return prefix + unit


def scope(uid, pid, ticks):
    proc = Path('/proc')/str(pid)
    def check():
        start = (proc/'stat').read_bytes().rsplit(b')', 1)[1].split()[19]
        owners = next(line.split()[1:] for line in (proc/'status').read_bytes().splitlines()
                      if line.startswith(b'Uid:'))
        if int(start) != ticks or owners != [str(uid).encode()]*4:
            raise ValueError('Process changed or belongs to another user')
    check()
    group = next((s[4:] for s in (proc/'cgroup').read_text().splitlines()
                  if s.startswith('0::/')), '')
    path = app_path(uid, group)
    result = (path, (Path('/sys/fs/cgroup')/path).stat().st_ino) if path else None
    check()
    return result


def classify(lease, rows, live=False):
    if not isinstance(rows, list) or len(rows) > 512:
        raise ValueError('Invalid inventory')
    guarded = 'guard' in lease
    if guarded:
        links = set()
        for _, _, _, name, index, _ in lease['rows']:
            try:
                if socket.if_nametoindex(name) == index:
                    links.add(index)
            except OSError:
                continue
    else:
        links = {r[4] for r in lease['rows']}
    groups = {}
    for row in rows:
        if (not isinstance(row, list) or len(row) != 5
                or any(type(v) is not int or not 0 <= v < 2**63 for v in row)):
            raise ValueError('Invalid application record')
        pid, ticks, mode, v4, v6 = row
        allowed = {v4, v6} <= links | {0}
        if (pid <= 1 or not ticks or mode > 2 or (not mode and (v4 or v6))
                or (not guarded and not allowed)):
            raise ValueError('Invalid application selection')
        try:
            key = scope(lease['uid'], pid, ticks)
        except (FileNotFoundError, ProcessLookupError):
            if live and not Path(f'/proc/{pid}').exists():
                continue
            raise
        if key is None:
            if live:
                lease['unsupported'] += 1
            if mode == 2 and 'guard' not in lease:
                raise ValueError('Override lacks a dedicated desktop scope')
            continue
        # The catch-all keeps an unapproved scope blocked. Its policy
        # must not clear valid assignments for unrelated applications.
        choice = (v4, v6) if mode and allowed else None
        if groups.setdefault(key, choice) != choice:
            if 'guard' not in lease:
                raise ValueError('Conflicting assignments in shared application scope')
            groups[key] = None
    assigned = {k: v for k, v in groups.items() if v is not None}
    if guarded:
        lease['blocked'] = len(groups) - len(assigned)
    if not assigned and not live:
        raise ValueError('No assigned application scopes')
    return assigned


def nft(script):
    return subprocess.run(['/usr/bin/nft', '-j', '-f', '-'], env=ENV, input=script.encode(),
                          capture_output=True, timeout=5, check=True).stdout


def desktop_slice(uid):
    path = f'user.slice/user-{uid}.slice/user@{uid}.service/app.slice'
    return path, (Path('/sys/fs/cgroup')/path).stat().st_ino


def attach(lease, groups, refresh=False):
    table = 'inet ' + lease['classifier']
    uid = lease['uid']
    rules = [f'create table {table}',
             f'add chain {table} classify {{ type route hook output priority mangle; }}',
             f'add chain {table} source {{ type nat hook postrouting priority srcnat; }}']
    if refresh:
        rules = [f'flush chain {table} classify']
    elif 'guard' in lease:
        rules.append(f'add chain {table} verify {{ type filter hook postrouting priority 110; }}')
    for (path, inode), choices in groups.items():
        if (Path('/sys/fs/cgroup')/path).stat().st_ino != inode:
            raise ValueError('Scope replaced')
        for family, index in zip(FAMILIES, choices):
            mark = next((m for f, _, m, _, i, gw in lease['rows']
                         if f == family and i == index and gw), None)
            action = f'meta mark set {mark} return' if mark else 'drop'
            rules.append(f'add rule {table} classify meta skuid {uid} meta mark 0 '
                         f'meta nfproto ipv{family[1]} meta l4proto {{ tcp, udp }} '
                         f'fib daddr type unicast socket cgroupv2 level {path.count("/")+1} '
                         f'"{path}" counter {action}')
    if 'guard' in lease:
        path, inode = lease['guard']
        if (Path('/sys/fs/cgroup')/path).stat().st_ino != inode:
            raise ValueError('Desktop slice changed')
        # An explicit assignment returns above. Cover new and unsupported
        # descendants from their first packet, including foreign marks.
        rules.append(f'add rule {table} classify meta skuid {uid} '
                     f'meta l4proto {{ tcp, udp }} fib daddr type != local '
                     f'socket cgroupv2 level {path.count("/")+1} "{path}" counter drop')
    for family, _, mark, _, index, _ in lease['rows']:
        if refresh or family != '-4':
            continue
        rules.append(f'add rule {table} source meta skuid {uid} meta mark {mark} '
                     f'meta oif {index} counter masquerade')
        if 'guard' in lease:
            # Output still sees the original interface. Check the final
            # route in postrouting, where socket cgroup matching is unavailable.
            rules.append(f'add rule {table} verify meta skuid {uid} meta mark {mark} '
                         f'meta oif != {index} counter drop')
    nft('\n'.join(rules) + '\n')
    for path, inode in groups:
        if (Path('/sys/fs/cgroup')/path).stat().st_ino != inode:
            raise ValueError('Scope replaced during attachment')


def verify_classifier(lease, groups):
    # Kernel handles are stable across counter changes and cgroup exits.
    # Never keep advertising a classifier after a firewall reload.
    name = lease['classifier']
    objects = json.loads(nft(f'list table inet {name}\n'))['nftables']
    rules = [obj['rule'] for obj in objects if 'rule' in obj]
    guarded = 'guard' in lease
    slots = len(lease['rows']) // 2
    expected = dict(classify=2*len(groups) + int(guarded), source=slots)
    if guarded:
        expected['verify'] = slots
    chains = {obj['chain']['name'] for obj in objects if 'chain' in obj}
    counts = collections.Counter(rule['chain'] for rule in rules)
    if chains != set(expected) or counts != collections.Counter(expected):
        raise ValueError('Routing classifier rules changed')
    return [(rule['chain'], rule['handle']) for rule in rules]


def publish(lease, groups):
    handles = verify_classifier(lease, groups)
    if handles != lease.setdefault('handles', handles):
        raise ValueError('Routing classifier was replaced')
    STATUS.mkdir(mode=0o700, exist_ok=True)
    STATUS.chmod(0o711)
    pending = STATUS/'pending'
    report = dict(uid=lease['uid'], guarded='guard' in lease, scopes=len(groups),
                  unsupported=lease.get('unsupported', 0))
    if report['guarded']:
        report['blocked'] = lease.get('blocked', 0)
        report['degraded'] = lease.get('degraded', False)
    pending.write_text(json.dumps(report))
    pending.chmod(0o644)
    pending.replace(STATUS/'current')


def rollback():
    (STATUS/'current').unlink(missing_ok=True)
    journal = STATE/'lease.json'
    if not journal.exists():
        return
    lease = json.loads(journal.read_bytes())
    if 'classifier' in lease:
        name = lease['classifier']
        if not re.fullmatch(r'lane_apps_[0-9a-f]{24}', name):
            raise ValueError('Invalid classifier journal')
        tables = json.loads(nft('list tables\n'))['nftables']
        if any(t.get('table', {}).get('name') == name and t['table']['family'] == 'inet'
               for t in tables):
            nft(f'delete table inet {name}\n')
    # Reconstruct only exact deletes from the root-private journal. Never flush.
    for family, kind, args in reversed(list(operations(lease))):
        try:
            ip(family, kind, 'del', *args)
        except subprocess.CalledProcessError as error:
            # A partial install or a previous cleanup may already have removed it.
            if kind == 'rule':
                remaining = ip(family, 'rule', 'show', read=True)
                if any(r.get('priority') == int(args[1]) and str(r.get('protocol')) == PROTO
                       for r in remaining):
                    raise error
            else:
                remaining = ip(family, 'route', 'show', 'table', 'all', read=True)
                if any(str(r.get('table')) == args[7] and str(r.get('protocol')) == PROTO
                       for r in remaining):
                    raise error
    journal.unlink()


def apply(lease, groups=None):
    if (STATE/'lease.json').exists():
        raise ValueError('Recovery required')
    if groups is not None:
        base = secrets.randbits(30) << 1 | 0x80000000
        marks = {m: hex(base + n) for n, (_, m) in enumerate(SLOTS)}
        rows = [[f, t, marks[m], *rest] for f, t, m, *rest in lease['rows']]
        lease = dict(lease, rows=rows, classifier='lane_apps_' + secrets.token_hex(12))
    pending = STATE/'pending'
    with pending.open('w') as output:
        json.dump(lease, output)
        output.flush()
        os.fsync(output.fileno())
    pending.replace(STATE/'lease.json')
    for family, kind, args in operations(lease):
        check_indices(lease)
        ip(family, kind, 'add', *args)
    check_indices(lease)
    if groups is not None:
        attach(lease, groups)
    return lease


def authorize(pid, uid, names, action=ACTION):
    # pkcheck binds the process to both its start time and kernel-reported UID.
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    subprocess.run(['/usr/bin/pkcheck', '--action-id', action, '--process', f'{pid},{start},{uid}',
                    '-d', 'links', ', '.join(names),
                    *([] if action == RESUME else ['--allow-user-interaction'])],
                   env=ENV, timeout=60, check=True, stdin=subprocess.DEVNULL)


def approval_path(uid):
    meta = APPROVALS.lstat()
    if not stat.S_ISDIR(meta.st_mode) or meta.st_uid or meta.st_mode & 0o022:
        raise ValueError('Unsafe approval directory')
    return APPROVALS/f'{uid}.json'


def remember(uid, names):
    validate(names)
    path = approval_path(uid)
    pending = path.with_suffix('.pending')
    pending.unlink(missing_ok=True)
    with pending.open('x') as output:
        json.dump(names, output)
        output.flush()
        os.fchmod(output.fileno(), 0o644)
        os.fsync(output.fileno())
    pending.replace(path)


def check_approval(uid, names):
    path = approval_path(uid)
    meta = path.lstat()
    if not stat.S_ISREG(meta.st_mode) or meta.st_uid or meta.st_mode & 0o022:
        raise ValueError('Unsafe approval file')
    approved = json.loads(path.read_bytes())
    validate(approved)
    if not set(names) <= set(approved):
        raise ValueError('Links outside saved approval')


def desktop_user(pid, uid):
    if pid <= 1 or uid == 0:
        raise ValueError("Expected a desktop user")


def receive(conn, deadline):
    request = bytearray()
    while b'\n' not in request and len(request) < 32768:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError('Inventory timeout')
        conn.settimeout(remaining)
        chunk = conn.recv(4096)
        if not chunk:
            break
        request.extend(chunk)
    if not request.endswith(b'\n') or request.count(b'\n') != 1 or len(request) >= 32768:
        raise ValueError('Invalid frame')
    conn.settimeout(3)
    return request


REFRESH_MS = 2000


def snapshot(conn, lease, deadline):
    guarded = 'guard' in lease
    if guarded and lease['guard'] != desktop_slice(lease['uid']):
        raise ValueError('Desktop slice replaced')
    conn.sendall(b'v4 snapshot\n' if guarded else b'v3 snapshot\n')
    response = receive(conn, min(deadline, time.monotonic()+3))
    if guarded and response == b'v4 stop\n':
        return None
    rows = json.loads(response)
    lease['unsupported'] = 0
    if guarded:
        lease.update(blocked=0, degraded=False)
    else:
        check_indices(lease)
    try:
        return classify(lease, rows, live=True)
    except (ValueError, OSError):
        if not guarded:
            raise
        lease['degraded'] = True
        # A bad inventory cannot release the desktop guard.
        return {}


def replace_groups(lease, groups):
    try:
        attach(lease, groups, refresh=True)
        return groups
    except (OSError, ValueError, subprocess.CalledProcessError):
        if 'guard' not in lease or not groups:
            raise
        # A short-lived app may disappear between inventory and nft commit.
        # Keep the parent guard while awaiting a fresh inventory.
        lease['degraded'] = True
        attach(lease, {}, refresh=True)
        return {}


def follow(conn, watch, lease, groups, deadline):
    while True:
        remaining = REFRESH_MS if deadline is None else math.ceil((deadline-time.monotonic())*1000)
        if remaining <= 0 or watch.poll(min(REFRESH_MS, remaining)):
            return
        if deadline is not None and deadline-time.monotonic() < 3:
            watch.poll(max(0, math.ceil((deadline-time.monotonic())*1000)))
            return
        updated = snapshot(conn, lease, deadline or time.monotonic()+3)
        if updated is None or watch.poll(0) or (deadline is not None and time.monotonic() >= deadline):
            return
        if updated != groups:
            # Check the old rules before permitting any refresh.
            if verify_classifier(lease, groups) != lease['handles']:
                raise ValueError('Routing classifier was replaced')
            groups = replace_groups(lease, updated)
            lease.pop('handles')
        publish(lease, groups)


def serve(conn):
    pid, uid, _ = struct.unpack('3i', conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
    desktop_user(pid, uid)
    # Linux 6.5+ SO_PEERPIDFD pins the original connecting process.
    peer = conn.getsockopt(socket.SOL_SOCKET, getattr(socket, 'SO_PEERPIDFD', 77))
    try:
        os.set_inheritable(peer, False)
        watch = select.poll()
        watch.register(peer, select.POLLIN)
        watch.register(conn, select.POLLIN)
        conn.settimeout(3)
        request = receive(conn, time.monotonic()+3)
        header, sep, payload = request[:-1].decode('ascii').partition('|')
        fields = header.split(' ')
        apps = fields[:2] == ['v2', 'apps']
        if header == 'v4 revoke' and not sep:
            authorize(pid, uid, [], RESUME)
            if not watch.poll(0):
                approval_path(uid).unlink(missing_ok=True)
                conn.sendall(b'v4 revoked\n')
            return
        saving = fields[:2] == ['v4', 'remember'] and not sep
        resume = fields[:2] == ['v4', 'resume'] and not sep
        guarded = resume or (fields[:2] == ['v4', 'guard'] and not sep)
        live = guarded or (fields[:2] == ['v3', 'apps'] and not sep)
        if apps and sep:
            rows = json.loads(payload)
        elif not saving and not live and (sep or fields[:2] != ['v1', 'lease']):
            raise ValueError('Unknown operation')
        version = fields[0].encode()
        names = fields[2:]
        validate(names)
        if watch.poll(0):
            return
        if (STATE/'lease.json').exists():
            raise ValueError('Recovery required')
        lease = plan(uid, names)
        groups = None
        if saving:
            authorize(pid, uid, names, REMEMBER)
            if not watch.poll(0) and lease == plan(uid, names) and not watch.poll(0):
                remember(uid, names)
                conn.sendall(b'v4 saved\n')
            return
        if guarded:
            if resume:
                check_approval(uid, names)
                authorize(pid, uid, names, RESUME)
            else:
                authorize(pid, uid, names, 'org.lane.routing.guard')
            groups = {}
        elif live:
            authorize(pid, uid, names, 'org.lane.routing.applications')
            if watch.poll(0):
                return
            groups = snapshot(conn, lease, time.monotonic()+3)
            unsupported = lease.pop('unsupported')
        elif apps:
            groups = classify(lease, rows)
            authorize(pid, uid, names, 'org.lane.routing.applications')
            if groups != classify(lease, rows):
                raise ValueError('Application scopes changed')
        else:
            authorize(pid, uid, names)
        if watch.poll(0) or lease != plan(uid, names) or watch.poll(0):
            return
        try:
            if resume:
                check_approval(uid, names)
            if guarded:
                lease['guard'] = desktop_slice(uid)
            installed = apply(lease, groups)
            if guarded:
                groups = snapshot(conn, installed, time.monotonic()+3)
                if groups is None or watch.poll(0):
                    return
                if groups:
                    groups = replace_groups(installed, groups)
                publish(installed, groups)
            elif live:
                installed['unsupported'] = unsupported
                publish(installed, groups)
            deadline = None if guarded else time.monotonic() + SESSION_MS/1000
            conn.sendall(version + b' active\n')
            if live:
                follow(conn, watch, installed, groups, deadline)
            else:
                watch.poll(SESSION_MS)
        finally:
            rollback()
        try:
            conn.sendall(version + b' restored\n')
        except (BrokenPipeError, ConnectionResetError):
            pass
    finally:
        os.close(peer)


def main():
    os.umask(0o077)
    if os.getuid() != 0 or os.geteuid() != 0:
        raise ValueError('This service requires a system unit')
    meta = STATE.lstat()
    if not stat.S_ISDIR(meta.st_mode) or meta.st_uid or meta.st_mode & 0o077:
        raise ValueError('Unsafe runtime directory')
    with (STATE/'lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if sys.argv[1:] == ['rollback']:
            rollback()
            return
        if (sys.argv[1:] != ['serve'] or os.getenv('LISTEN_PID') != str(os.getpid())
                or os.getenv('LISTEN_FDS') != '1'):
            raise ValueError('Missing systemd activation')
        with socket.socket(fileno=3) as listener:
            if listener.family != socket.AF_UNIX or listener.getsockname() != '/run/lane-routing.sock':
                raise ValueError('Unexpected listener')
            listener.settimeout(3)
            conn, _ = listener.accept()
            with conn:
                serve(conn)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'Lane routing: {error}', file=sys.stderr)
        sys.exit(1)
