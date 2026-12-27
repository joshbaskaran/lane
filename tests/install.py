"""Exercise the preview lifecycle in a disposable desktop home."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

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

    # Native stand-ins preserve /proc/exe and argv across a real atomic update.
    fixture = home / 'fixture.c'
    fixture.write_text(r'''
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc != 2) return 1;
    if (!strcmp(argv[1], "--version")) return puts("Lane fixture") < 0;
    FILE *out = fopen(argv[1], "w");
    fprintf(out, "%d", getpid());
    fclose(out);
    for (;;) pause();
}
''')
    subprocess.run(['cc', fixture, '-o', alt], check=True)
    run('install', source=alt)
    updated = home/'updated'
    updated.write_bytes(alt.read_bytes() + b'new')
    updated.chmod(0o700)
    ctl = home/'systemctl'
    ctl.write_text('''#!/bin/sh
set -eu
cd "$HOME"
case "$*" in
    "--user show lane.service -p MainPID --value") cat daemon ;;
    "--user try-restart lane.service")
        kill "$(cat daemon)"
        rm daemon
        "$HOME/.local/bin/lane" daemon </dev/null >/dev/null 2>&1 &
        while [ ! -s daemon ]; do sleep 0.01; done ;;
    *) exit 1 ;;
esac
''')
    ctl.chmod(0o700)
    env['PATH'] = td + ':' + env['PATH']
    procs = []
    try:
        for mode in ('daemon', '--tray'):
            procs.append(subprocess.Popen([installed, mode], cwd=home, env=env))
            for _ in range(100):
                if (home/mode).exists() and (home/mode).read_text():
                    break
                time.sleep(.01)
            assert int((home/mode).read_text()) == procs[-1].pid
        run('update', source=updated)
        for proc in procs:
            proc.wait(timeout=3)
        before = [(home/m).read_text() for m in ('daemon', '--tray')]
        run('update', source=updated)
        assert before == [(home/m).read_text() for m in ('daemon', '--tray')]
        for mode in ('daemon', '--tray'):
            pid = int((home/mode).read_text())
            assert Path(f'/proc/{pid}/exe').samefile(installed)
        print('PASS  active daemon and tray refresh')
    finally:
        for proc in procs:
            proc.terminate()
            proc.wait()
        for mode in ('daemon', '--tray'):
            if (home/mode).exists() and (home/mode).read_text():
                pid = int((home/mode).read_text())
                if Path(f'/proc/{pid}/exe').exists() and Path(f'/proc/{pid}/exe').samefile(installed):
                    os.kill(pid, 15)
