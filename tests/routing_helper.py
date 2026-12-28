"""Exercise the system helper with isolated routes and simulated Polkit."""
import importlib.util
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
if len(sys.argv) == 1:
    if os.getuid() == 0:
        sys.exit('Run this test as your ordinary desktop user')
    subprocess.run(['/usr/bin/bwrap', '--unshare-user', '--uid', '0',
                    '--gid', '0', '--unshare-net', '--unshare-pid',
                    '--die-with-parent', '--cap-add', 'CAP_NET_ADMIN',
                    '--ro-bind', '/', '/', '--proc', '/proc', '--dev', '/dev',
                    '--tmpfs', '/run', '--', '/usr/bin/python3', '-IS', __file__,
                    str(os.stat('/proc/self/ns/net').st_ino)], check=True, timeout=40)
    sys.exit(0)

if (os.stat('/proc/self/ns/net').st_ino == int(sys.argv[1])
        or socket.if_nameindex() != [(1, 'lo')] or os.getuid() != 0
        or Path('/proc/self/uid_map').read_text().split()[::2] != ['0', '1']):
    sys.exit('Expected a fresh unprivileged test namespace')

spec = importlib.util.spec_from_file_location('routing', ROOT/'packaging/routing/helper.py')
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)
helper.STATE.mkdir(mode=0o700)
ip = helper.ip
uid = os.getuid()
names = ['test-a', 'test-b']
for i, name in enumerate(names, 1):
    ip('link', 'add', name, 'type', 'dummy')
    ip('link', 'set', name, 'up')
    ip('addr', 'add', f'192.0.{i}.2/24', 'dev', name)
    ip('route', 'add', 'default', 'via', f'192.0.{i}.1', 'dev', name, 'metric', str(i))
    if i == 1:
        ip('-6', 'addr', 'add', '2001:db8:1::2/64', 'dev', name, 'nodad')
        ip('-6', 'route', 'add', 'default', 'via', '2001:db8:1::1', 'dev', name)


def selected(mark, family='-4', user=uid):
    dest = '203.0.113.8' if family == '-4' else '2001:db8:8::1'
    try:
        return ip(family, 'route', 'get', dest, 'mark', mark, 'uid', str(user), read=True)[0]['dev']
    except subprocess.CalledProcessError as error:
        if b'unreachable' in error.stderr:
            return None
        raise


def state():
    return [ip(f, 'rule', 'show', read=True) for f in helper.FAMILIES] + [
        ip(f, 'route', 'show', 'table', 'all', read=True) for f in helper.FAMILIES]


first, second = [slot[1] for slot in helper.SLOTS]
for invalid in [[], ['lo'], ['test-a', 'test-a'], ['-force'], ['test-a\n'], ['test-a', 'test-b', 'extra']]:
    try:
        helper.validate(invalid)
    except ValueError:
        continue
    raise AssertionError('Accepted an invalid request')
baseline = state()
lease = helper.plan(uid, names)
assert selected(second) == names[0]
helper.apply(lease)
assert selected(first) == names[0] and selected(second) == names[1]
assert selected('0') == names[0]
with socket.socket(type=socket.SOCK_DGRAM) as probe:
    probe.setsockopt(socket.SOL_SOCKET, socket.SO_MARK, int(second, 16))
    probe.connect(('203.0.113.8', 9050))
    assert probe.getsockname()[0] == '192.0.2.2'
assert selected(first, '-6') == names[0] and selected(second, '-6') is None
helper.rollback()
helper.rollback()
assert state() == baseline
print('PASS  scoped dual-stack marks, unavailable family, unchanged ordinary routes and rollback')

# With an existing foreign entry, refuse setup without changing anything.
ip('route', 'add', 'unreachable', 'default', 'table', '31940')
conflict = state()
try:
    helper.plan(uid, names)
except ValueError:
    pass
else:
    raise AssertionError('Accepted occupied table')
assert state() == conflict
ip('route', 'del', 'unreachable', 'default', 'table', '31940')

# Simulate loss between individual netlink changes, before normal cleanup.
pid = os.fork()
if not pid:
    def interrupted(*args):
        ip(*args)
        if args[1] == 'route':
            os.kill(os.getpid(), signal.SIGKILL)
    helper.ip = interrupted
    helper.apply(lease)
    os._exit(1)
assert os.waitpid(pid, 0)[1] == signal.SIGKILL
helper.rollback()
assert state() == baseline
print('PASS  collision refusal and journal recovery after SIGKILL')

# Exercise real kernel peer credentials and the request handler without a host bus.
try:
    helper.desktop_user(os.getpid(), 0)
except ValueError:
    pass
else:
    raise AssertionError('Root client accepted')
# There is one mapped UID in this namespace. Simulate desktop eligibility
# only after verifying the normal UID guard rejects namespace root.
helper.desktop_user = lambda pid, uid: None
left, right = socket.socketpair()
with left, right, patch.object(helper, 'authorize', side_effect=PermissionError) as auth:
    right.sendall(b'v1 lease test-a test-b\n')
    try:
        helper.serve(left)
    except PermissionError:
        pass
    auth.assert_called_once_with(os.getpid(), uid, names)
assert state() == baseline
left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    with patch.object(helper, 'authorize', return_value=None):
        helper.serve(left)
    os._exit(0)
left.close()
right.settimeout(5)
right.sendall(b'v1 lease test-a test-b\n')
assert right.recv(128) == b'v1 active\n'
assert selected(second) == names[1]
right.close()
assert os.waitpid(pid, 0)[1] == 0 and state() == baseline
print('PASS  denial and session disconnect with simulated authorization')

# The release interval is fixed. Accelerate only the simulated test worker.
assert helper.SESSION_MS == 60_000
left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    helper.SESSION_MS = 100
    with patch.object(helper, 'authorize', return_value=None):
        helper.serve(left)
    os._exit(0)
left.close()
with right, right.makefile('rb') as replies:
    right.settimeout(5)
    right.sendall(b'v1 lease test-a test-b\n')
    assert replies.readline() == b'v1 active\n'
    assert replies.readline() == b'v1 restored\n'
    assert state() == baseline
assert os.waitpid(pid, 0)[1] == 0

# A duplicate socket held by a descendant must not prolong the lease.
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
    listener.bind('/run/test-routing.sock')
    listener.listen()
    pid = os.fork()
    if not pid:
        listener.close()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.connect('/run/test-routing.sock')
            client.sendall(b'v1 lease test-a test-b\n')
            assert client.recv(64) == b'v1 active\n'
            if not os.fork():
                # Hold the connection open until the worker closes its end.
                client.recv(64)
                os._exit(0)
            os._exit(0)
    conn, _ = listener.accept()
    with conn, patch.object(helper, 'authorize', return_value=None):
        helper.serve(conn)
    assert os.waitpid(pid, 0)[1] == 0
assert state() == baseline
print('PASS  automatic expiry, cleanup confirmation and caller exit with inherited descriptor')

prefix = 'user.slice/user-1000.slice/user@1000.service/app.slice/'
app = prefix + 'app-steam-123.scope'
assert helper.app_path(1000, app + '/worker') == app
assert helper.app_path(1001, app) is None
assert helper.app_path(1000, prefix + 'app-x";.scope') is None
# The disposable network namespace inherits the test runner's real cgroup.
inherited = next(s[4:] for s in Path("/proc/self/cgroup").read_text().splitlines() if s.startswith("0::/"))
host_uid = int(Path("/proc/self/uid_map").read_text().split()[1])
path = helper.app_path(host_uid, inherited) or "user.slice"
fixture = (path, (Path('/sys/fs/cgroup')/path).stat().st_ino)
index = socket.if_nametoindex(names[1])
row = [123, 10, 2, index, 0]
with patch.object(helper, 'scope', return_value=fixture):
    for bad in [[row, [124, 11, 0, 0, 0]], [[123, 10, 2, 999, 0]], [[True]*5]]:
        try:
            helper.classify(lease, bad)
        except ValueError:
            continue
        raise AssertionError('Accepted invalid application inventory')
    groups = helper.classify(lease, [row])
helper.nft('create table inet observer\n'
           'add chain inet observer count { type filter hook postrouting priority 110; }\n'
           'add rule inet observer count oifname "test-b" ip saddr 192.0.2.2 counter\n')
left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    with patch.object(helper, 'scope', return_value=fixture), patch.object(helper, 'authorize') as auth:
        helper.serve(left)
        assert auth.call_args.args[-1] == 'org.lane.routing.applications'
    os._exit(0)
left.close()
right.settimeout(5)
right.sendall(b'v2 apps test-a test-b|' + json.dumps([row]).encode() + b'\n')
assert right.recv(128) == b'v2 active\n'
with socket.socket(type=socket.SOCK_DGRAM) as udp, socket.socket() as tcp:
    udp.sendto(b'lane', ('203.0.113.8', 9050))
    tcp.setblocking(False)
    tcp.connect_ex(('203.0.113.8', 9051))
with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as udp:
    try:
        udp.sendto(b'blocked', ('2001:db8:8::1', 9050))
    except PermissionError:
        pass
    else:
        raise AssertionError('IPv6 assignment did not block')
observed = json.loads(helper.nft('list table inet observer\n'))['nftables']
assert observed[-1]['rule']['expr'][-1]['counter']['packets'] == 2
right.close()
assert os.waitpid(pid, 0)[1] == 0 and state() == baseline
assert b'lane_apps_' not in helper.nft('list tables\n')
pid = os.fork()
if not pid:
    helper.apply(lease, groups)
    os.kill(os.getpid(), signal.SIGKILL)
assert os.waitpid(pid, 0)[1] == signal.SIGKILL
helper.rollback()
tables = helper.nft('list tables\n')
assert b'observer' in tables and b'lane_apps_' not in tables and state() == baseline
print('PASS  ordinary TCP and UDP egress and source, IPv6 block, shared scope conflict and recovery')

# Each next snapshot request is a barrier for the preceding atomic replacement.
left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    helper.REFRESH_MS = 50
    with patch.object(helper, 'scope', return_value=fixture), patch.object(helper, 'authorize') as auth:
        helper.serve(left)
        auth.assert_called_once()
    os._exit(0)
left.close()
with right, right.makefile('rb') as replies:
    right.settimeout(5)
    right.sendall(b'v3 apps test-a test-b\n')
    assert replies.readline() == b'v3 snapshot\n'
    right.sendall(b'[]\n')
    assert replies.readline() == b'v3 active\n'
    assert replies.readline() == b'v3 snapshot\n'
    primary = [123, 10, 1, socket.if_nametoindex(names[0]), 0]
    for port, (rows, packets) in enumerate([([row], 3), ([primary], 3), ([row], 4), ([], 4)], 9100):
        right.sendall(json.dumps(rows).encode() + b'\n')
        assert replies.readline() == b'v3 snapshot\n'
        report = json.loads((helper.STATUS/"current").read_bytes())
        assert report == dict(uid=uid, guarded=False, scopes=len(rows), unsupported=0)
        with socket.socket(type=socket.SOCK_DGRAM) as udp:
            udp.sendto(b'live', ('203.0.113.8', port))
        observed = json.loads(helper.nft('list table inet observer\n'))['nftables']
        assert observed[-1]['rule']['expr'][-1]['counter']['packets'] == packets
    right.sendall(b'[]\n')
    assert replies.readline() == b'v3 snapshot\n'
    right.sendall(b'[]\n')
    right.shutdown(socket.SHUT_WR)
    assert replies.readline() == b'v3 restored\n'
assert os.waitpid(pid, 0)[1] == 0 and state() == baseline
assert b'lane_apps_' not in helper.nft('list tables\n')
assert not (helper.STATUS/"current").exists()
print('PASS  live discovery, reassignment, removal and cleanup under one authorization')

left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    helper.REFRESH_MS = 50
    with patch.object(helper, 'scope', return_value=fixture), patch.object(helper, 'authorize'):
        try:
            helper.serve(left)
        except ValueError as error:
            assert 'Invalid application selection' in str(error)
            os._exit(0)
    os._exit(1)
left.close()
with right, right.makefile('rb') as replies:
    right.settimeout(5)
    right.sendall(b'v3 apps test-a test-b\n')
    assert replies.readline() == b'v3 snapshot\n'
    right.sendall(json.dumps([row]).encode() + b'\n')
    assert replies.readline() == b'v3 active\n'
    assert replies.readline() == b'v3 snapshot\n'
    right.sendall(b'[[123,10,2,999,0]]\n')
    assert replies.readline() == b''
assert os.waitpid(pid, 0)[1] == 0 and state() == baseline
assert b'lane_apps_' not in helper.nft('list tables\n')
print('PASS  unauthorized link in a live update ends the lease and restores routing')

# A firewall manager can replace a chain without touching Lane's client.
# Even a same-size replacement must invalidate the live report.
for replacement in (False, True):
    installed = helper.apply(dict(lease, guard=fixture), {})
    helper.publish(installed, {})
    current = helper.STATUS/'current'
    original = current.stat().st_ino
    name = installed['classifier']
    helper.nft(f'flush chain inet {name} classify\n')
    if replacement:
        helper.nft(f'add rule inet {name} classify counter\n')
    try:
        helper.publish(installed, {})
    except ValueError:
        pass
    else:
        raise AssertionError('Advertised a changed firewall as active')
    assert current.stat().st_ino == original
    helper.rollback()
    assert not current.exists() and state() == baseline
print('PASS  removed or replaced classifier rules invalidate the heartbeat')

# Pending recovery belongs to the rollback service, never a new requester.
helper.apply(lease)
left, right = socket.socketpair()
with left, right, patch.object(helper, 'authorize') as auth:
    right.sendall(b'v4 guard test-a test-b\n')
    try:
        helper.serve(left)
    except ValueError as error:
        assert 'Recovery required' in str(error)
    else:
        raise AssertionError('Overwrote a pending recovery')
    auth.assert_not_called()
assert selected(second) == names[1]
helper.rollback()
assert state() == baseline
print('PASS  pending recovery refuses new authorization without modifying routes')


guarded = dict(lease, guard=fixture, unsupported=0)
other = ('other.scope', 12345)
with patch.object(helper, 'scope', side_effect=lambda u, p, t: fixture if p == 123 else other):
    for rejected in ([[124, 1, 2, 999, 0]], [[124, 1, 0, 0, 0]],
                     [[124, 1, 2, index, 0], [125, 1, 0, 0, 0]]):
        assert helper.classify(guarded, [row, *rejected], live=True) == {fixture: (index, 0)}
        assert guarded['blocked'] == 1
print('PASS  conflicting, unassigned and out-of-session choices isolate only affected scopes')


def blocked(port):
    with socket.socket(type=socket.SOCK_DGRAM) as udp:
        try:
            udp.sendto(b'first', ('203.0.113.8', port))
        except PermissionError:
            return
    raise AssertionError('Guard leaked an unclassified packet')


# Use namespace-private approval storage only.
helper.APPROVALS = Path('/run/test-approvals')
helper.APPROVALS.mkdir(mode=0o711)
with patch.object(helper.subprocess, 'run') as run:
    helper.authorize(os.getpid(), uid, names, helper.RESUME)
    assert '--allow-user-interaction' not in run.call_args.args[0]
    helper.authorize(os.getpid(), uid, names, helper.REMEMBER)
    assert '--allow-user-interaction' in run.call_args.args[0]


def setup_request(request, action, reply=None, deny=False):
    left, right = socket.socketpair()
    with left, right, patch.object(helper, 'authorize', side_effect=PermissionError if deny else None) as auth:
        right.sendall(request)
        try:
            helper.serve(left)
        except (FileNotFoundError, PermissionError, ValueError):
            if reply:
                raise
        else:
            assert reply and right.recv(64) == reply
        if action:
            assert auth.call_args.args[-1] == action
        else:
            auth.assert_not_called()
    assert state() == baseline


setup_request(b'v4 resume test-a\n', None)
setup_request(b'v4 remember test-a\n', helper.REMEMBER, deny=True)
assert not helper.approval_path(uid).exists()
setup_request(b'v4 remember test-a\n', helper.REMEMBER, b'v4 saved\n')
setup_request(b'v4 resume test-b\n', None)
setup_request(b'v4 resume test-a\n', helper.RESUME, deny=True)
try:
    helper.check_approval(uid+1, names[:1])
except FileNotFoundError:
    pass
else:
    raise AssertionError('Approval crossed user accounts')
setup_request(b'v4 revoke\n', helper.RESUME, b'v4 revoked\n')
setup_request(b'v4 resume test-a\n', None)
setup_request(b'v4 remember test-a test-b\n', helper.REMEMBER, b'v4 saved\n')
helper.check_approval(uid, names[1:])
print('PASS  separate admin consent, silent resume, active user, link limits and revocation')

left, right = socket.socketpair()
pid = os.fork()
if not pid:
    right.close()
    helper.SESSION_MS = 10
    helper.REFRESH_MS = 60
    with patch.object(helper, 'desktop_slice', return_value=fixture), \
            patch.object(helper, 'scope', side_effect=lambda u, p, t: fixture if p == 123 else None), \
            patch.object(helper, 'authorize') as auth:
        helper.serve(left)
        auth.assert_called_once_with(os.getppid(), uid, names, helper.RESUME)
    os._exit(0)
left.close()
with right, right.makefile('rb') as replies:
    right.settimeout(5)
    right.sendall(b'v4 resume test-a test-b\n')
    assert replies.readline() == b'v4 snapshot\n'
    blocked(9200)
    with socket.socket() as tcp:
        tcp.setblocking(False)
        tcp.connect_ex(('203.0.113.8', 9200))
        table = json.loads((helper.STATE/'lease.json').read_bytes())['classifier']
        rules = json.loads(helper.nft(f'list chain inet {table} classify\n'))['nftables']
        assert rules[-1]['rule']['expr'][-2]['counter']['packets'] == 2
    with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as udp:
        try:
            udp.sendto(b'first', ('2001:db8:8::1', 9200))
        except PermissionError:
            pass
        else:
            raise AssertionError('Unclassified IPv6 packet escaped')
    ip('link', 'set', 'lo', 'up')
    with socket.socket(type=socket.SOCK_DGRAM) as local:
        local.bind(('127.0.0.1', 0))
        local.settimeout(1)
        local.sendto(b'local', local.getsockname())
        assert local.recv(16) == b'local'
    ip('link', 'set', 'lo', 'down')
    right.sendall(b'[[124,10,2,0,0]]\n')
    assert replies.readline() == b'v4 active\n'
    assert replies.readline() == b'v4 snapshot\n'
    assert json.loads((helper.STATUS/'current').read_bytes()) == dict(
        uid=uid, guarded=True, scopes=0, unsupported=1, blocked=0, degraded=False)
    blocked(9201)
    right.sendall(b'null\n')
    assert replies.readline() == b'v4 snapshot\n'
    assert json.loads((helper.STATUS/'current').read_bytes())['degraded']
    blocked(9206)
    right.sendall(json.dumps([row]).encode() + b'\n')
    assert replies.readline() == b'v4 snapshot\n'
    assert not json.loads((helper.STATUS/'current').read_bytes())['degraded']
    with socket.socket(type=socket.SOCK_DGRAM) as udp:
        udp.sendto(b'assigned', ('203.0.113.8', 9202))
    observed = json.loads(helper.nft('list table inet observer\n'))['nftables']
    assert observed[-1]['rule']['expr'][-1]['counter']['packets'] == 5
    # Removing both the private lookup and terminal rule exposes the main
    # default. The independent egress guard must reject that wrong interface.
    for priority in ('31942', '31943'):
        ip('-4', 'rule', 'del', 'pref', priority)
    blocked(9205)
    rules = json.loads(helper.nft(f'list chain inet {table} verify\n'))['nftables']
    assert rules[-1]['rule']['expr'][-2]['counter']['packets'] == 1
    right.sendall(b'[[123,10,2,999,0]]\n')
    assert replies.readline() == b'v4 snapshot\n'
    blocked(9203)
    assert json.loads((helper.STATUS/'current').read_bytes())['blocked'] == 1
    ip('link', 'del', names[1])
    right.sendall(json.dumps([row]).encode() + b'\n')
    assert replies.readline() == b'v4 snapshot\n'
    blocked(9204)
    right.sendall(b'v4 stop\n')
    assert replies.readline() == b'v4 restored\n'
assert os.waitpid(pid, 0)[1] == 0
assert state()[:2] == baseline[:2]
assert all(str(r.get('table')) not in ('31940', '31942') for family in state()[2:] for r in family)
assert not (helper.STATUS/'current').exists()
assert b'lane_apps_' not in helper.nft('list tables\n')
print('PASS  guard precedes discovery, blocks unknown TCP/UDP, survives expiry and restores on exit')
