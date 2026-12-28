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
    preview = json.loads(run('policy', '--json'))
    assert preview['revision'] == 0
    assert all(a['source'] == 'none' and a['ipv4'] == a['ipv6'] == 'unassigned'
               for a in preview['applications'])
    assert 'no changes applied' in run('policy')
    run('policy', '--bad', expected=2)
    run('routing-session', 'lo', expected=2)
    run('routing-session', '--apps', expected=2)
    run('routing-session', '--guard', expected=2)
    run('routing-session', '--remember', 'lo', expected=2)
    run('routing-session', '--revoke', 'extra', expected=2)
    run('routing-session', '--apps', 'test0', 'test0', expected=2)
    run('routing-session', 'test0', 'test0', expected=2)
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
    key = next(a['identity'] for a in groups if os.getpid() in a['pids'])
    missing = {'name':'missing13', 'index':99999}
    row = [key, {'name':'Test', 'primary':missing, 'policy':'Strict'}]
    saved = folder / 'networks.sqlite3'
    with sqlite3.connect(saved) as db:
        db.execute('CREATE TABLE preferences(id INTEGER PRIMARY KEY, revision INTEGER, body BLOB)')
        db.execute('INSERT INTO preferences VALUES(1,7,?)', (json.dumps([None,[row]]).encode(),))
    db.close()
    saved.chmod(0o600)
    before = saved.read_bytes()
    preview = json.loads(run('policy', '--json'))
    app = next(a for a in preview['applications'] if os.getpid() in a['pids'])
    assert preview['revision'] == 7 and app['source'] == 'override'
    assert app['ipv4'] == app['ipv6'] == 'blocked' and saved.read_bytes() == before
    with sqlite3.connect(saved) as db:
        db.execute('UPDATE preferences SET body=?', (json.dumps([None,[row,row]]).encode(),))
    db.close()
    run('policy', '--json', expected=1)
    print('PASS  Saved policy preview, missing interface and duplicate rejection')
    print('PASS  CLI version, help, argument validation and read-only UTC usage')
