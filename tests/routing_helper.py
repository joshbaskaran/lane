"""Exercise the system helper with isolated routes and simulated Polkit."""
import importlib.util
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
