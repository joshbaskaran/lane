"""Offline CLI contract checks. Use a temporary data directory, never user history."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
import tomllib

binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/lane').resolve()


def run(*args, expected=0):
    result = subprocess.run([binary, *args], text=True, capture_output=True, timeout=10)
    if result.returncode != expected:
        raise RuntimeError(f'{args} returned {result.returncode}: {result.stderr}')
    return result.stdout


with tempfile.TemporaryDirectory() as directory:
    os.environ['XDG_DATA_HOME'] = directory
    version = tomllib.loads(Path('Cargo.toml').read_text())['package']['version']
    assert run('--version').strip() == f'Lane {version}'
    assert '--tray' in run('--help')
    groups = json.loads(run('identify', '--json'))
    assert any(os.getpid() in app['pids'] for app in groups)
    run('identify', '--bad', expected=2)
    run('daemon', '--json', expected=2)
    run('usage', '--invalid', expected=2)
    assert json.loads(run('usage', '--json')) == []
    folder = Path(directory) / 'lane'
    assert json.loads(run('diagnostics', '--json'))['events'] == []
    assert not folder.exists()
    folder.mkdir(mode=0o700)
    database = folder / 'usage.sqlite3'
    day = int(time.time() // 86400)
    with sqlite3.connect(database) as db:
        db.execute('CREATE TABLE usage(day,link,kind,app,rx,tx)')
        db.executemany('INSERT INTO usage VALUES(?,?,?,?,?,?)', [
            (day - 1, 'old', 'Ethernet', '', 200, 140),
            (day, 'test0', 'Ethernet', '', 25, 42),
        ])
    db.close()
    before = database.read_bytes()
    assert json.loads(run('usage', '--json')) == [
        dict(network='test0', source='Ethernet', application='', down=25, up=42)
    ]
    assert 'old' not in run('usage')
    assert database.read_bytes() == before
    assert list(folder.iterdir()) == [database]
    assert 'Diagnostics on' in run('diagnostics', 'on')
    assert 'Diagnostics off' in run('diagnostics', 'off')
    assert '0 events' in run('diagnostics', 'clear')
    assert (folder / 'diagnostics.sqlite3').stat().st_mode & 0o777 == 0o600
    run('diagnostics', 'bad', expected=2)
    print('PASS  CLI version, help, argument validation and read-only UTC usage')
