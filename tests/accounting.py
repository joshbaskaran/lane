"""Test the real daemon and an unrelated TCP client inside private namespaces."""
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time


def test(directory):
    if (int(sys.argv[1]) == os.stat('/proc/self/ns/net').st_ino
            or socket.if_nameindex() != [(1, 'lo')]
            or Path('/proc/self/uid_map').read_text().split()[2:] != ['1']):
        raise RuntimeError('Missing private test namespaces')
    subprocess.run(['/usr/bin/ip', 'link', 'set', 'lo', 'up'], check=True)
    path = Path(directory) / 'lane'
    path.mkdir()
    (path / 'usage.lock').touch()
    db = sqlite3.connect(path / 'usage.sqlite3')
    db.executescript("""
        CREATE TABLE preferences(id INTEGER PRIMARY KEY, enabled INTEGER, keep INTEGER);
        INSERT INTO preferences VALUES(1,1,30);
        CREATE TABLE collection(id INTEGER PRIMARY KEY, background INTEGER, epoch INTEGER);
        INSERT INTO collection VALUES(1,1,1);
        CREATE TABLE outside_apps(id INTEGER PRIMARY KEY, enabled INTEGER);
        INSERT INTO outside_apps VALUES(1,1);
    """)
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen()
        with socket.create_connection(listener.getsockname()) as client, listener.accept()[0] as server:
            client.sendall(b'x')
            server.recv(1)
            daemon = subprocess.Popen(['target/debug/lane', 'daemon'],
                                      env={'XDG_DATA_HOME': directory, 'PATH': '/usr/bin:/bin'})
            try:
                for _ in range(16):
                    time.sleep(1)
                    if daemon.poll() is not None:
                        raise RuntimeError('Daemon exited')
                    client.sendall(bytes(1024))
                    server.recv(1024, socket.MSG_WAITALL)
                    rows = db.execute("SELECT app,rx,tx FROM usage WHERE kind='TCP'").fetchall()
                    if rows:
                        if len(rows) != 1 or rows[0][0] != Path(sys.executable).resolve().name or min(rows[0][1:]) < 1024:
                            raise RuntimeError(f'Incorrect totals {rows}')
                        print('PASS  outside executable and bidirectional TCP totals without a window')
                        return
                raise RuntimeError('No external TCP history')
            finally:
                daemon.terminate()
                daemon.wait(timeout=4)
                db.close()


if __name__ == '__main__':
    if len(sys.argv) == 1:
        subprocess.run([
            '/usr/bin/bwrap', '--unshare-user', '--uid', str(os.getuid()),
            '--gid', str(os.getgid()), '--unshare-net', '--unshare-pid',
            '--die-with-parent', '--cap-add', 'CAP_NET_ADMIN',
            '--ro-bind', '/', '/', '--proc', '/proc', '--dev-bind', '/dev', '/dev',
            '--tmpfs', '/run', '--tmpfs', '/tmp', '--', '/usr/bin/python3', '-IS',
            __file__, str(os.stat('/proc/self/ns/net').st_ino),
        ], check=True, timeout=30)
    else:
        with tempfile.TemporaryDirectory(dir='/tmp') as directory:
            test(directory)
