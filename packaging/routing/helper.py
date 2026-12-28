"""Socket-activated Lane routing service. Run only from the system unit."""
import fcntl
import ipaddress
import json
import os
from pathlib import Path
import re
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


def rollback():
    journal = STATE/'lease.json'
    if not journal.exists():
        return
    lease = json.loads(journal.read_bytes())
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


def apply(lease):
    if (STATE/'lease.json').exists():
        raise ValueError('Recovery required')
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


def authorize(pid, uid, names):
    # pkcheck binds the process to both its start time and kernel-reported UID.
    start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
    subprocess.run(['/usr/bin/pkcheck', '--action-id', ACTION, '--process', f'{pid},{start},{uid}',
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
        with conn.makefile('rb', buffering=0) as stream:
            request = stream.readline(256)
        if not request.endswith(b'\n') or len(request) >= 256:
            raise ValueError('Invalid frame')
        fields = request[:-1].decode('ascii').split(' ')
        if fields[:2] != ['v1', 'lease']:
            raise ValueError('Unknown operation')
        names = fields[2:]
        validate(names)
        if watch.poll(0):
            return
        lease = plan(uid, names)
        authorize(pid, uid, names)
        if watch.poll(0) or lease != plan(uid, names) or watch.poll(0):
            return
        try:
            apply(lease)
            conn.sendall(b'v1 active\n')
            # EOF, process death, any further input or the hard timeout ends it.
            watch.poll(SESSION_MS)
        finally:
            rollback()
        try:
            conn.sendall(b'v1 restored\n')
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
