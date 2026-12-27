"""Executed only inside a fresh bubblewrap filesystem and network."""
import json
from pathlib import Path
import select
import socket
import subprocess
import sys
import time

IPC = Path('/run/systemd/resolve/io.systemd.Resolve')
QUESTION = b'\x04lane\x04test\0\0\x01\0\x01'
REQUEST = json.dumps({
    'method': 'io.systemd.Resolve.ResolveHostname',
    'parameters': {'name': 'lane.test', 'family': socket.AF_INET, 'flags': 0},
}).encode() + b'\0'


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def lookup(upstream, answer, cached):
    with socket.socket(socket.AF_UNIX) as ipc:
        ipc.settimeout(3)
        ipc.connect(str(IPC))
        ipc.sendall(REQUEST)
        data = bytearray()
        count = 0
        while not data.endswith(b'\0'):
            ready, _, _ = select.select([ipc, upstream], [], [], 3)
            require(ready, 'Resolver did not answer')
            if upstream in ready:
                count += 1
                require(not cached and count == 1, 'Unexpected upstream cache miss')
                query, sender = upstream.recvfrom(4096)
                require(query[12:27].lower() == QUESTION, 'Unexpected DNS question')
                # Include an empty EDNS OPT record when requested.
                opt = b'\0\0\x29\x04\xd0\0\0\0\0\0\0' if query[11] else b''
                response = (query[:2] + b'\x81\x80\0\x01\0\x01\0\0' + query[10:27]
                            + b'\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04' + answer + opt)
                upstream.sendto(response, sender)
            if ipc in ready:
                part = ipc.recv(65536)
                require(part, 'Resolver closed the IPC connection')
                data.extend(part)
        result = json.loads(data[:-1])
        require(count == int(not cached), f'Unexpected cache hit {result}')
        addresses = result.get('parameters', {}).get('addresses', [])
        require([bytes(row['address']) for row in addresses] == [answer],
                f'Unexpected resolver reply: {result}')


def run():
    mounts = {row.split()[4]: row.split(' - ')[1].split()[0]
              for row in Path('/proc/self/mountinfo').read_text().splitlines()}
    require(socket.gethostname() == 'lane-lab' and socket.if_nameindex() == [(1, 'lo')]
            and all(mounts.get(path) == 'tmpfs' for path in ('/etc', '/run', '/tmp')),
            'Missing private lab mounts or network namespace')
    for args in (["link", "add", "lane0", "type", "dummy"],
                 ["addr", "add", "192.0.2.1/24", "dev", "lane0"],
                 ["link", "set", "lane0", "up"],
                 ["route", "add", "default", "dev", "lane0"]):
        subprocess.run(["/usr/bin/ip", *args], check=True)
    # All writable paths below are tmpfs mounts created by the launcher.
    Path('/etc/passwd').write_text('systemd-resolve:x:0:0::/:/bin/false\n')
    Path('/etc/group').write_text('systemd-resolve:x:0:\n')
    Path('/etc/systemd/resolved.conf').write_text(
        '[Resolve]\nDNS=127.0.0.2\nFallbackDNS=\nDNSSEC=no\nLLMNR=no\n'
        'MulticastDNS=no\nCache=yes\nCacheFromLocalhost=yes\n')
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as upstream:
        upstream.bind(('127.0.0.2', 53))
        for generation in range(2):
            answer = bytes([192, 0, 2, int(sys.argv[1]) + generation])
            daemon = subprocess.Popen(['/usr/lib/systemd/systemd-resolved'])
            try:
                for _ in range(150):
                    require(daemon.poll() is None, 'Resolver exited during startup')
                    if IPC.is_socket():
                        with socket.socket(socket.AF_UNIX) as probe:
                            if probe.connect_ex(str(IPC)) == 0:
                                break
                    time.sleep(0.02)
                else:
                    raise RuntimeError('Varlink resolver unavailable')
                lookup(upstream, answer, False)
                lookup(upstream, answer, True)
            finally:
                daemon.kill()
                daemon.wait()
            with socket.socket(socket.AF_UNIX) as probe:
                require(probe.connect_ex(str(IPC)) != 0, 'IPC still active after crash')


try:
    run()
except Exception as error:
    sys.exit(f'{type(error).__name__}: {error}')
