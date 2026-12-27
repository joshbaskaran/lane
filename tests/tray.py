"""Exercise Lane's real menu on a disposable session bus and Xwayland display."""
import ctypes as c
import os
from pathlib import Path
import secrets
import subprocess as sp
import sys
import tempfile
import time

import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

WATCHER = 'org.kde.StatusNotifierWatcher'


class Watcher(dbus.service.Object):
    item = None

    @dbus.service.method(WATCHER, in_signature='s', out_signature='', sender_keyword='sender')
    def RegisterStatusNotifierItem(self, service, sender=None):
        self.item = sender

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='ss', out_signature='v')
    def Get(self, interface, name):
        return dbus.Boolean(name == 'IsStatusNotifierHostRegistered')

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='s', out_signature='a{sv}')
    def GetAll(self, interface):
        return {'IsStatusNotifierHostRegistered': dbus.Boolean(True)}


def pump(seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        GLib.MainContext.default().iteration(False)
        time.sleep(.01)


def windows(lib, display):
    root = lib.XDefaultRootWindow(display)
    unused = c.c_ulong()
    handles = c.POINTER(c.c_ulong)()
    count = c.c_uint()
    lib.XQueryTree(display, root, c.byref(unused), c.byref(unused), c.byref(handles), c.byref(count))
    result = []
    for i in range(count.value):
        x, y, w, h, border, depth = [c.c_uint() for _ in range(6)]
        if lib.XGetGeometry(display, handles[i], c.byref(unused),
                            *[c.byref(a) for a in (x, y, w, h, border, depth)]) and w.value >= 800:
            result.append(handles[i])
    lib.XFree(handles)
    return result


def close(lib, display, first):
    # XClientMessageEvent with WM_DELETE_WINDOW, on our private display.
    event = (c.c_long * 24)()
    event[0], event[3], event[4] = 33, display.value, first
    event[5] = lib.XInternAtom(display, b'WM_PROTOCOLS', 0)
    event[6] = 32
    event[7] = lib.XInternAtom(display, b'WM_DELETE_WINDOW', 0)
    lib.XSendEvent(display, first, 0, 0, c.byref(event))
    lib.XSync(display, 0)
    pump(.8)


def exercise(bus, watcher, display_name):
    lib = c.CDLL('libX11.so.6')
    lib.XOpenDisplay.restype = c.c_void_p
    display = c.c_void_p(lib.XOpenDisplay(display_name.encode()))
    assert display.value
    app = sp.Popen(['target/debug/lane', '--tray'])
    try:
        pump(2)
        if watcher is None:
            first, = windows(lib, display)
            close(lib, display, first)
            assert app.wait(timeout=4) == 0
            print('PASS  ordinary close without a tray host')
            return
        assert watcher.item and app.poll() is None
        menu = dbus.Interface(bus.get_object(watcher.item, '/MenuBar'), 'com.canonical.dbusmenu')
        _, layout = menu.GetLayout(0, 1, dbus.Array(['label'], signature='s'))
        ids = {str(node[1]['label']): node[0] for node in layout[2] if 'label' in node[1]}

        def choose(label):
            menu.Event(ids[label], 'clicked', dbus.Int32(0), dbus.UInt32(0))
            pump(.8)

        choose('Setup')
        first, = windows(lib, display)
        close(lib, display, first)
        assert app.poll() is None and not windows(lib, display)
        choose('Usage')
        assert len(windows(lib, display)) == 1
        choose('Networks')
        assert len(windows(lib, display)) == 1
        choose('Quit Lane')
        assert app.wait(timeout=4) == 0
        print('PASS  D-Bus menu, close to tray, reopen, reuse and quit')
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=4)


def run():
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    with tempfile.TemporaryDirectory() as td:
        auth = td + '/auth'
        Path(auth).touch(mode=0o600)
        display = ':' + str(1500 + os.getpid() % 10000)
        sp.run(['xauth', '-f', auth, 'add', display, '.', secrets.token_hex(16)], check=True)
        server = sp.Popen(['Xwayland', display, '-auth', auth, '-geometry', '1200x800',
                           '-nolisten', 'tcp', '-noreset'], stderr=sp.DEVNULL)
        try:
            time.sleep(1)
            assert server.poll() is None
            os.environ.update(DISPLAY=display, XAUTHORITY=auth, XDG_SESSION_TYPE='x11', XDG_DATA_HOME=td)
            os.environ.pop('WAYLAND_DISPLAY', None)
            exercise(bus, None, display)
            name = dbus.service.BusName(WATCHER, bus, do_not_queue=True)
            watcher = Watcher(name, '/StatusNotifierWatcher')
            exercise(bus, watcher, display)
        finally:
            server.terminate()
            server.wait(timeout=4)


if __name__ == '__main__':
    if len(sys.argv) == 1:
        sp.run(['dbus-run-session', '--', sys.executable, '-I', __file__, 'private'], check=True)
    else:
        run()
