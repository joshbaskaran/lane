"""Stage system integration files without touching systemd or the host bus."""
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET

source = Path(__file__).resolve().parents[1]/'packaging/routing'
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    subprocess.run(['make', '-s', '-C', source, 'stage', f'DESTDIR={root}'], check=True)
    policy = ET.parse(root/'usr/share/polkit-1/actions/org.lane.routing.policy')
    actions = policy.findall('action')
    assert [a.attrib['id'] for a in actions] == ['org.lane.routing.lease', 'org.lane.routing.applications', 'org.lane.routing.guard',
        'org.lane.routing.remember', 'org.lane.routing.resume']
    for action in actions:
        assert [action.findtext('defaults/allow_'+mode) for mode in ('any', 'inactive', 'active')] == [
            'no', 'no', 'yes' if action.attrib['id'] == 'org.lane.routing.resume' else 'auth_admin']
    helper = root/'usr/libexec/lane-routing/helper.py'
    assert helper.read_bytes() == (source/'helper.py').read_bytes()
    assert helper.stat().st_mode & 0o7777 == 0o644
    units = root/'usr/lib/systemd/system'
    subprocess.run(['systemd-analyze', 'verify', *units.iterdir()], check=True)
    assert 'ExecStopPost=' in (units/'lane-routing.service').read_text()
    assert 'Conflicts=lane-routing.socket lane-routing.service' in (units/'lane-routing-rollback.service').read_text()
    print('PASS  staged units, service cleanup and separate enrollment and active-session actions')
