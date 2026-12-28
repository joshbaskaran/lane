"""Fixed, disposable shared-desktop fixture. Called inside the Lane lab only."""
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time

if (os.getpid() != 1 or len(sys.argv) != 3 or sys.argv[2] not in ('4', '6')
        or os.stat('/proc/self/ns/net').st_ino == int(sys.argv[1])
        or socket.if_nameindex() != [(1, 'lo')] or os.getuid() != 0):
    sys.exit('Expected a fresh isolated network namespace')


v6 = sys.argv[2] == '6'
family = socket.AF_INET6 if v6 else socket.AF_INET
destination = '2001:db8:3::5' if v6 else '203.0.113.5'
table = 'ip6' if v6 else 'ip'
size = 44 if v6 else 24


def ip(*args):
    if args[0] != 'link':
        args = ('-6' if v6 else '-4', *args)
    subprocess.run(['/usr/bin/ip', *args], check=True)


links = ('lab-a', 'lab-b')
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
        FAMILY daddr DESTINATION meta l4proto { tcp, udp } th dport 9050 queue num 42
    }
    chain source {
        type nat hook postrouting priority srcnat; policy accept;
        FAMILY daddr DESTINATION masquerade
    }
}
""".replace("FAMILY", table).replace("DESTINATION", destination))


def owner(proto, port):
    # Reject reused ports and shared descriptors. No app-provided names or marks.
    rows = Path('/proc/net/' + proto + ('6' if v6 else '')).read_text().splitlines()[1:]
    inodes = [r.split()[9] for r in rows if int(r.split()[1].split(':')[1], 16) == port]
    if len(inodes) != 1 or inodes[0] == '0':
        return None
    owners = set()
    for proc in Path('/proc').glob('[0-9]*'):
        try:
            if not (proc/'ns/net').samefile('/proc/self/ns/net'):
                continue
            exe = (proc/'exe').resolve(strict=True)
            for fd in (proc/'fd').iterdir():
                if os.readlink(fd) == f'socket:[{inodes[0]}]' and (proc/'exe').samefile(exe):
                    owners.add((proc, exe))
        except (FileNotFoundError, ProcessLookupError):
            continue
    return owners.pop()[1] if len(owners) == 1 else None


def classify(default, exceptions):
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
    exe = owner(proto, int.from_bytes(header[-4:-2], 'big'))
    mark = exceptions.get(exe, default) if exe else None
    # NFQA_VERDICT_HDR followed by NFQA_MARK. Unresolved ownership drops.
    data = struct.pack('!I', int(bool(mark))) + attrs[1][:4]
    data += struct.pack('=HH', 8, 3) + struct.pack('!I', mark or 0)
    # Two separate attributes, unlike configuration messages.
    body = struct.pack('!BBH', 0, 0, 42) + struct.pack('=HH', 12, 2) + data
    queue.sendto(struct.pack('=IHHII', 16+len(body), 0x301, 1, 2, 0) + body, (0, 0))
    return exe


def counters():
    return {k.strip(): int(v.split()[9]) for line in Path('/proc/net/dev').read_text().splitlines()
            if ':' in line for k, v in [line.split(':')] if k.strip() in links}


bash = Path('/usr/bin/bash')
python = Path('/usr/bin/python3').resolve()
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
            for child, exe, expected in [(play, bash, 1), (web, python, default)]:
                before = counters()
                child.stdin.write(b'go\n')
                child.stdin.flush()
                actual = classify(default, {bash: 1})
                time.sleep(.01)
                after = counters()
                if actual != exe or any(after[n]-before[n] != int(i == expected)
                                        for i,n in enumerate(links, 1)):
                    raise RuntimeError(('concurrent', exe, actual, before, after))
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
            ip('route', 'del', 'default', 'table', '102')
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
            ip('route', 'add', 'default', 'dev', links[1], 'table', '102')

subprocess.run(['/usr/bin/nft', 'delete', 'table', table, 'desktop'], check=True)
for mark in ('1', '2'):
    for pref in ('90', '91'):
        ip('rule', 'del', 'pref', pref, 'fwmark', mark)
    ip('route', 'del', 'default', 'table', str(100 + int(mark)))
before = counters()
with socket.socket(family, type=socket.SOCK_DGRAM) as probe:
    probe.sendto(b'x', (destination, 9050))
after = counters()
if after['lab-a'] != before['lab-a'] + 1 or after['lab-b'] != before['lab-b']:
    raise RuntimeError('Original network did not recover')
