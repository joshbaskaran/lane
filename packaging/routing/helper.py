"""Socket-activated Lane routing service. Run only from the system unit."""
import fcntl
import ipaddress
import json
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

STATE = Path('/run/lane-routing')
ACTION = 'org.lane.routing.lease'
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


def classify(lease, rows):
    if not isinstance(rows, list) or not 1 <= len(rows) <= 512:
        raise ValueError('Invalid inventory')
    links = {r[4] for r in lease['rows']}
    groups = {}
    for row in rows:
        if (not isinstance(row, list) or len(row) != 5
                or any(type(v) is not int or not 0 <= v < 2**63 for v in row)):
            raise ValueError('Invalid application record')
        pid, ticks, mode, v4, v6 = row
        if (pid <= 1 or not ticks or mode > 2 or (not mode and (v4 or v6))
                or not {v4, v6} <= links | {0}):
            raise ValueError('Invalid application selection')
        key = scope(lease['uid'], pid, ticks)
        if key is None:
            if mode == 2:
                raise ValueError('Override lacks a dedicated desktop scope')
            continue
        choice = (v4, v6) if mode else None
        if groups.setdefault(key, choice) != choice:
            raise ValueError('Conflicting assignments in shared application scope')
    assigned = {k: v for k, v in groups.items() if v is not None}
    if not assigned:
        raise ValueError('No assigned application scopes')
    return assigned


def nft(script):
    return subprocess.run(['/usr/bin/nft', '-j', '-f', '-'], env=ENV, input=script.encode(),
                          capture_output=True, timeout=5, check=True).stdout


def attach(lease, groups):
    table = 'inet ' + lease['classifier']
    uid = lease['uid']
    rules = [f'create table {table}',
             f'add chain {table} classify {{ type route hook output priority mangle; }}',
             f'add chain {table} source {{ type nat hook postrouting priority srcnat; }}']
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
    for family, _, mark, _, index, _ in lease['rows']:
        if family != '-4':
            continue
        rules.append(f'add rule {table} source meta skuid {uid} meta mark {mark} '
                     f'meta oif {index} counter masquerade')
    nft('\n'.join(rules) + '\n')
    for path, inode in groups:
        if (Path('/sys/fs/cgroup')/path).stat().st_ino != inode:
            raise ValueError('Scope replaced during attachment')


def rollback():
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
    if groups:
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
    if groups:
        attach(lease, groups)


def authorize(pid, uid, names, action=ACTION):
    # pkcheck binds the process to both its start time and kernel-reported UID.
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    subprocess.run(['/usr/bin/pkcheck', '--action-id', action, '--process', f'{pid},{start},{uid}',
                    '-d', 'links', ', '.join(names), '--allow-user-interaction'],
                   env=ENV, timeout=60, check=True, stdin=subprocess.DEVNULL)


def desktop_user(pid, uid):
    if pid <= 1 or uid == 0:
        raise ValueError("Expected a desktop user")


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
        request = bytearray()
        while b'\n' not in request and len(request) < 32768:
            chunk = conn.recv(4096)
            if not chunk:
                break
            request.extend(chunk)
        if not request.endswith(b'\n') or request.count(b'\n') != 1 or len(request) >= 32768:
            raise ValueError('Invalid frame')
        header, sep, payload = request[:-1].decode('ascii').partition('|')
        fields = header.split(' ')
        apps = fields[:2] == ['v2', 'apps']
        if apps and sep:
            rows = json.loads(payload)
        elif sep or fields[:2] != ['v1', 'lease']:
            raise ValueError('Unknown operation')
        version = fields[0].encode()
        names = fields[2:]
        validate(names)
        if watch.poll(0):
            return
        lease = plan(uid, names)
        groups = None
        if apps:
            groups = classify(lease, rows)
            authorize(pid, uid, names, 'org.lane.routing.applications')
            if groups != classify(lease, rows):
                raise ValueError('Application scopes changed')
        else:
            authorize(pid, uid, names)
        if watch.poll(0) or lease != plan(uid, names) or watch.poll(0):
            return
        try:
            apply(lease, groups)
            conn.sendall(version + b' active\n')
            # EOF, process death, any further input or the hard timeout ends it.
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
