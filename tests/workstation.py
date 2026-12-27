"""Run after cargo build --locked. No real uplinks or host DNS are used."""
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
APP = """
import socket
while input() == 'probe':
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.connect(('203.0.113.5', 9050))
            sock.send(b'lane')
            print(sock.getsockname()[0], flush=True)
    except OSError:
        print('blocked', flush=True)
"""
ETH = '192.0.2.10'
WIFI = '198.51.100.10'


def isolated():
    # A completely private mount masks the resolver client for this test.
    with tempfile.TemporaryDirectory(dir=ROOT / 'target') as directory:
        fake = Path(directory) / 'resolvectl'
        fake.write_text('''#!/bin/sh
case "$1" in
dns) echo "Link 1 ($2): 192.0.2.53" ;;
*) echo "Link 1 ($2): no" ;;
esac
''')
        fake.chmod(0o755)
        subprocess.run([
            '/usr/bin/bwrap', '--unshare-user', '--uid', str(os.getuid()),
            '--gid', str(os.getgid()), '--unshare-net', '--unshare-pid',
            '--die-with-parent', '--cap-add', 'CAP_NET_ADMIN',
            '--ro-bind', '/', '/', '--proc', '/proc', '--dev-bind', '/dev', '/dev',
            '--setenv', 'XDG_DATA_HOME', '/run/test-data',
            '--tmpfs', '/run', '--ro-bind', '/etc/resolv.conf', os.path.realpath('/etc/resolv.conf'), '--dev-bind', fake, '/usr/bin/resolvectl',
            '--', '/usr/bin/python3', '-IS', __file__, str(os.stat('/proc/self/ns/net').st_ino),
        ], check=True,timeout=40)


def ip(*args):
    subprocess.run(['/usr/bin/ip', *args], check=True)


def up(name, address):
    ip('link', 'set', name, 'up')
    gateway = address.rsplit('.', 1)[0] + '.1'
    ip('route', 'replace', 'default', 'via', gateway, 'dev', name,
       'metric', '10' if name == 'ethernet' else '20')


def launch(*args):
    return subprocess.Popen([ROOT / 'target/debug/lane', 'launch', *args, '--',
                             '/usr/bin/python3', '-IS', '-c', APP],
                            text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)


def counters():
    data = subprocess.check_output([
        '/usr/bin/nft', '-j', 'list', 'chain', 'ip', 'lane_test', 'output'
    ])
    return [expr['counter']['packets']
            for entry in json.loads(data)['nftables'] if 'rule' in entry
            for expr in entry['rule']['expr'] if 'counter' in expr]


def expect(app, expected):
    deadline = time.monotonic() + 6
    while True:
        before = counters()
        app.stdin.write('probe\n')
        app.stdin.flush()
        if not select.select([app.stdout], [], [], 6)[0]:
            raise RuntimeError('Timed out waiting for guest')
        reply = app.stdout.readline().strip()
        # Wait for pasta to emit the packet in the outer test namespace.
        # A keyless WireGuard device may reject transmission outright.
        attached = reply in (ETH, WIFI)
        until = time.monotonic() + (1 if attached else .1)
        while True:
            after = counters()
            if time.monotonic() >= until or (attached and before != after):
                break
            time.sleep(.01)
        delta = [b - a for a, b in zip(before, after, strict=True)]
        if (reply not in (ETH, WIFI) or (expected == "blocked" and app.args[2] == "vpn")) and any(delta):
            raise RuntimeError(f"Unexpected physical output during transition: {delta}")
        if reply == expected:
            allowed = {ETH: [1, 0], WIFI: [0, 1]}.get(expected, [0, 0])
            if delta != allowed:
                raise RuntimeError(f'{expected}: unexpected Ethernet/Wi-Fi output {delta}')
            return
        if not reply or time.monotonic() > deadline:
            raise RuntimeError(f'Expected {expected}, received {reply!r}')
        time.sleep(.1)


def run():
    if (int(sys.argv[1]) == os.stat('/proc/self/ns/net').st_ino
            or socket.if_nameindex() != [(1, 'lo')]
            or len(Path('/proc/self/uid_map').read_text().split()) != 3
            or Path('/proc/self/uid_map').read_text().split()[-1] != '1'):
        raise RuntimeError('Missing private test namespaces')
    for name, address in [('ethernet', ETH), ('wifi', WIFI)]:
        ip('link', 'add', name, 'type', 'dummy')
        ip('addr', 'add', address + '/24', 'dev', name)
        up(name, address)
    subprocess.run(['/usr/bin/nft', '-f', '-'], check=True, text=True, input="""
table ip lane_test {
    chain output {
        type filter hook output priority filter; policy accept;
        oifname "ethernet" ip daddr 203.0.113.5 udp dport 9050 counter
        oifname "wifi" ip daddr 203.0.113.5 udp dport 9050 counter
    }
}
""")
    diagnostics = [ROOT / 'target/debug/lane', 'diagnostics']
    subprocess.run([*diagnostics, 'on'], check=True)
    clients = []
    try:
        clients.append(launch('ethernet', '--backup', 'wifi'))
        clients.append(launch('wifi'))
        clients.append(launch('ethernet'))
        primary, peer, strict = clients
        expect(primary, ETH)
        expect(peer, WIFI)
        expect(strict, ETH)
        ip('link', 'set', 'ethernet', 'down')
        expect(primary, WIFI)
        expect(peer, WIFI)
        expect(strict, 'blocked')
        up('ethernet', ETH)
        expect(primary, ETH)
        expect(strict, ETH)
        ip('link', 'set', 'ethernet', 'down')
        expect(primary, WIFI)
        ip('link', 'set', 'wifi', 'down')
        for app in clients:
            expect(app, 'blocked')
        up('ethernet', ETH)
        expect(primary, ETH)
        expect(strict, ETH)
        expect(peer, 'blocked')
        up('wifi', WIFI)
        expect(peer, WIFI)
        expect(primary, ETH)
        for attempt in range(2):
            ip('link', 'add', 'vpn', 'type', 'wireguard')
            ip('addr', 'add', '203.0.113.10/24', 'dev', 'vpn')
            ip('link', 'set', 'vpn', 'up')
            ip('route', 'add', 'default', 'dev', 'vpn', 'metric', '30')
            if attempt == 0:
                clients.append(launch('vpn'))
                expect(clients[-1], '203.0.113.10')
                ip('link', 'del', 'vpn')
                expect(clients[-1], 'blocked')
        time.sleep(1)
        expect(clients[-1], 'blocked')
        expect(primary, ETH)
        report = subprocess.check_output([*diagnostics, '--json'], text=True)
        events = [item['event'] for item in json.loads(report)['events']]
        if not {'strict_requested', 'backup_requested'} <= set(events):
            raise RuntimeError('Launch policies missing from report')
        sequence = iter(events)
        if not all(kind in sequence for kind in ['primary', 'blocked', 'backup', 'restored']):
            raise RuntimeError(f'Missing failover transitions {events}')
        if any(value in report for value in ['ethernet', 'wifi', 'python3', '203.0.113.5']):
            raise RuntimeError('Report contained launch details')
        print('PASS  redacted diagnostics preserve failover order')
        print('PASS  strict VPN deletion and replacement')
        print('PASS  simultaneous launches, automatic backup, strict block and recovery')
    finally:
        for app in clients:
            if app.poll() is None:
                app.stdin.write('quit\n')
                app.stdin.flush()
                app.wait(timeout=5)


if __name__ == '__main__':
    if len(sys.argv) == 1:
        isolated()
    else:
        run()
