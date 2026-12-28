"""Read-only comparison of Lane's real process inventory with the system helper."""
import collections
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('routing', root/'packaging/routing/helper.py')
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)
uid = os.getuid()
if not uid:
    sys.exit('Run as the desktop user')
binary = sys.argv[1] if len(sys.argv) > 1 else root/'target/debug/lane'
report = json.loads(subprocess.check_output([binary, 'policy', '--json'], timeout=15))
scopes = collections.defaultdict(set)
counts = collections.Counter()
for app in report['applications']:
    for pid in app['pids']:
        try:
            proc = Path('/proc')/str(pid)
            ticks = int((proc/'stat').read_bytes().rsplit(b')', 1)[1].split()[19])
            key = helper.scope(uid, pid, ticks)
            if key is None:
                counts['unsupported'] += 1
                continue
            try:
                helper.scope(uid, pid, ticks+1)
            except ValueError:
                pass
            else:
                raise AssertionError('Accepted stale start time')
            scopes[key].add(json.dumps(app['identity'], sort_keys=True))
            counts['verified'] += 1
            for family in ('firefox', 'steam', 'wine', 'proton', 'battle.net'):
                if family in app['name'].lower():
                    counts[family] += 1
        except (FileNotFoundError, ProcessLookupError):
            counts['exited'] += 1
print(dict(counts), 'scopes', len(scopes), 'shared', sum(len(v)>1 for v in scopes.values()))
if not scopes:
    sys.exit('No eligible live desktop scope to verify')
