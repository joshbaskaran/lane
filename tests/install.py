"""Exercise the preview lifecycle in a disposable desktop home."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/lane').resolve()
manager = Path(sys.argv[2] if len(sys.argv) > 2 else 'packaging/manage.py').resolve()
with tempfile.TemporaryDirectory(prefix='lane home ') as td:
    home = Path(td)
    env = dict(HOME=td, PATH='/usr/bin:/bin', XDG_DATA_HOME=str(home/'data'), XDG_CONFIG_HOME=str(home/'config'))

    def run(action, ok=True, source=binary):
        result = subprocess.run([sys.executable, '-IS', manager, action, '--binary', source],
                                env=env, capture_output=True, text=True, timeout=20)
        assert (result.returncode == 0) == ok, (action, result.stderr)

    installed = home / '.local/bin/lane'
    startup = home / 'config/autostart/lane.desktop'
    desktop = home / 'data/applications/lane.desktop'
    installed.parent.mkdir(parents=True)
    installed.write_text('unmanaged')
    run('install', False)
    assert installed.read_text() == 'unmanaged'
    installed.unlink()
    run('install')
    run('install', False)
    assert installed.read_bytes() == binary.read_bytes()
    assert f'Exec="{installed}" --live' in desktop.read_text() and not startup.exists()
    run('autostart-on')
    assert f'Exec="{installed}" --tray' in startup.read_text()
    run('update', False, home/'absent')
    assert installed.read_bytes() == binary.read_bytes()
    alt = home/'new'
    alt.write_text('#!/bin/sh\necho "Lane test"\n')
    alt.chmod(0o700)
    run('update', source=alt)
    assert installed.read_bytes() == alt.read_bytes() and startup.exists()
    run('autostart-off')
    assert not startup.exists()
    history = home/'data/lane/usage.sqlite3'
    history.write_bytes(b'preserve')
    original = desktop.read_bytes()
    desktop.write_text('custom')
    run('uninstall', False)
    assert installed.exists() and desktop.read_text() == 'custom'
    desktop.write_bytes(original)
    run('autostart-on')
    run('uninstall')
    assert not any(p.exists() for p in (startup, desktop, installed))
    assert history.read_bytes() == b'preserve'
    print('PASS  install, update, login startup, conflict handling and uninstall')
