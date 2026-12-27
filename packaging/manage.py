#!/usr/bin/env python3
"""Manage a local Lane preview. No network, root access or service activation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile


def xdg(variable, fallback):
    value = Path(os.environ.get(variable, ''))
    return value if value.is_absolute() else Path.home() / fallback


def digest(data):
    return hashlib.sha256(data).hexdigest()


def replace(path, data, mode):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        try:
            temp.write(data)
            temp.flush()
            os.fchmod(temp.fileno(), mode)
            os.fsync(temp.fileno())
            os.replace(temp.name, path)
        finally:
            Path(temp.name).unlink(missing_ok=True)


def read(path):
    if path.is_symlink():
        raise ValueError(f'Refusing linked file {path}')
    if not path.exists():
        return None
    info = path.stat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_nlink != 1:
        raise ValueError(f'Expected a regular file owned by you at {path}')
    return path.read_bytes()


def desktop(binary, option):
    path = str(binary)
    if any(ord(c) < 32 or c in '"`$\\%' for c in path):
        raise ValueError('Unsupported character in desktop executable path')
    return ('[Desktop Entry]\nType=Application\nName=Lane\n'
            'Comment=Inspect network usage and launch applications\n'
            f'Exec="{path}" {option}\nIcon=network-workgroup\n'
            'Terminal=false\nCategories=Network;Utility;\n').encode()


def manage(action, source):
    if os.getuid() == 0 or os.geteuid() != os.getuid():
        raise ValueError('Run as your regular desktop user')
    data = xdg('XDG_DATA_HOME', '.local/share')
    config = xdg('XDG_CONFIG_HOME', '.config')
    binary = Path.home() / '.local/bin/lane'
    launcher = data / 'applications/lane.desktop'
    startup = config / 'autostart/lane.desktop'
    manifest = data / 'lane/preview-install.json'
    raw = read(manifest)
    if (action == 'install') != (raw is None):
        raise ValueError('Already installed. Use update.' if raw else 'No managed preview installed.')
    files = [binary, launcher, startup]
    prior = {path: read(path) for path in files}
    if raw is not None:
        recorded = json.loads(raw)
        if not isinstance(recorded, dict) or set(recorded) - {str(p) for p in files}:
            raise ValueError("Invalid preview manifest or changed installation paths")
        for path, content in prior.items():
            if recorded.get(str(path)) != (digest(content) if content is not None else None):
                raise ValueError(f'File changed outside Lane. Check {path} before continuing.')
        if str(binary) not in recorded or str(launcher) not in recorded:
            raise ValueError('Invalid preview manifest or changed installation paths')
    elif any(content is not None for content in prior.values()):
        raise ValueError('Existing Lane files found. Keep them or move them aside before installing.')

    desired = prior.copy()
    if action == 'uninstall':
        desired = dict.fromkeys(files)
    elif action in ('install', 'update'):
        version = subprocess.check_output([source.resolve(), '--version'], text=True, timeout=10)
        if not version.startswith('Lane '):
            raise ValueError('Expected a Lane binary')
        desired[binary] = source.read_bytes()
        desired[launcher] = desktop(binary, '--live')
        if prior[startup] is not None:
            desired[startup] = desktop(binary, '--tray')
    else:
        desired[startup] = desktop(binary, '--tray') if action == 'autostart-on' else None

    changed = []
    try:
        for path, content in desired.items():
            if prior[path] == content:
                continue
            if content is None:
                path.unlink()
            else:
                replace(path, content, 0o700 if path == binary else 0o600)
            changed.append(path)
        if action == 'uninstall':
            manifest.unlink()
        else:
            hashes = {str(p): digest(b) for p, b in desired.items() if b is not None}
            replace(manifest, json.dumps(hashes, sort_keys=True).encode(), 0o600)
    except OSError:
        for path in reversed(changed):
            if prior[path] is None:
                path.unlink(missing_ok=True)
            else:
                replace(path, prior[path], 0o700 if path == binary else 0o600)
        raise
    if action == 'uninstall':
        print('Removed the managed preview. Saved data and independent services are unchanged.')
    else:
        print(f'Lane at {binary}. Tray at login is {"on" if desired[startup] else "off"}.')
        if action == 'update':
            print('Quit and reopen Lane to use the updated build.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['install', 'update', 'autostart-on', 'autostart-off', 'uninstall'])
    parser.add_argument('--binary', type=Path, default=Path(__file__).resolve().with_name('lane'))
    args = parser.parse_args()
    os.umask(0o077)
    try:
        manage(args.action, args.binary)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f'Lane installer: {error}')
