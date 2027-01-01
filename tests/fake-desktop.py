#!/usr/bin/python3
"""Stands in for the desktop in tests: shortcuts, notifications and the file manager."""
import os, pathlib, sys
import dbus, dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

G, N, F, T = "org.freedesktop.portal.GlobalShortcuts", "org.freedesktop.Notifications", "org.freedesktop.FileManager1", "kinescope.Test"
out = pathlib.Path(os.environ["FAKE_DIR"])
DESKTOP, SESSION = "/org/freedesktop/portal/desktop", None
# pleamar-wm looks at its file when an app sets up its shortcuts, and at no other time.
PLEAMAR = "pleamar" in sys.argv
KEYS = pathlib.Path(os.environ["HOME"]) / ".config/pleamar/keys.conf"


def note(line):
    with (out / "desktop").open("a") as f:
        print(line, file=f)


class Request(dbus.service.Object):
    @dbus.service.signal("org.freedesktop.portal.Request", signature="ua{sv}")
    def Response(self, code, results):
        pass


class Desktop(dbus.service.Object):
    named, owner = set(), None

    def answer(self, sender, options, results, code=0):
        path = f"{DESKTOP}/request/{sender[1:].replace('.', '_')}/{options['handle_token']}"
        request = Request(self.connection, path)

        def respond():
            request.Response(code, results)
            request.remove_from_connection()

        # Before the method returns, sometimes: real desktops can be this quick.
        respond() if (out / "quick").exists() else GLib.timeout_add(30, respond)
        return dbus.ObjectPath(path)

    @dbus.service.method("org.freedesktop.host.portal.Registry", in_signature="sa{sv}", sender_keyword="sender")
    def Register(self, app, options, sender):
        note(f"register {app}")
        self.named.add(sender)

    @dbus.service.method(G, in_signature="a{sv}", out_signature="o", sender_keyword="sender")
    def CreateSession(self, options, sender):
        global SESSION
        assert sender in self.named, "it has to say who it is first"
        SESSION = f"{DESKTOP}/session/{sender[1:].replace('.', '_')}/{options['session_handle_token']}"
        self.owner = sender
        return self.answer(sender, options, {"session_handle": SESSION})

    @dbus.service.method(G, in_signature="oa(sa{sv})sa{sv}", out_signature="o", sender_keyword="sender")
    def BindShortcuts(self, session, shortcuts, parent, options, sender):
        assert session == SESSION
        if (out / "refuse").exists():
            return self.answer(sender, options, {}, 1)
        # The user removed the keys for pausing.
        bound = [(i, {"description": o["description"], "trigger_description": "" if i == "pause" else o["preferred_trigger"].replace("ALT", "Alt")}) for i, o in shortcuts]
        if PLEAMAR:
            note("bind")
            lines = [line.split() for line in KEYS.read_text().splitlines()]
            chosen = {line[1]: line[2] for line in lines if line[0] == "shortcut"}
            bound = [(i, {"trigger_description": chosen.get(i, o["preferred_trigger"].replace("ALT", "Alt").replace("F", "f"))}) for i, o in shortcuts]
        return self.answer(sender, options, {"shortcuts": dbus.Array(bound, signature="(sa{sv})")})

    @dbus.service.method(G, in_signature="osa{sv}")
    def ConfigureShortcuts(self, session, parent, options):
        assert session == SESSION
        note("configure")
        if PLEAMAR:
            return
        self.ShortcutsChanged(session, dbus.Array([("save", {"trigger_description": "Ctrl+F1"})], signature="(sa{sv})"))

    @dbus.service.signal(G, signature="oa(sa{sv})")
    def ShortcutsChanged(self, session, shortcuts):
        pass

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return dbus.UInt32(1 if (out / "old").exists() else 2)

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return {"version": self.Get(interface, "version")}

    @dbus.service.method("org.freedesktop.portal.OpenURI", in_signature="sha{sv}", out_signature="o")
    def OpenFile(self, parent, file, options):
        fd = file.take()
        note(f"open {os.readlink(f'/proc/self/fd/{fd}')}")
        os.close(fd)
        return dbus.ObjectPath(f"{DESKTOP}/request/x/y")

    @dbus.service.signal(G, signature="osta{sv}")
    def Activated(self, session, id, time, options):
        pass

    @dbus.service.method(T, in_signature="s")
    def Press(self, id):
        if self.connection.name_has_owner(self.owner or "none.none"):
            self.Activated(dbus.ObjectPath(SESSION), id, dbus.UInt64(1), dbus.Dictionary({}, signature="sv"))


class Notifications(dbus.service.Object):
    last = 0

    @dbus.service.method(N, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replaces, icon, title, body, actions, hints, timeout):
        self.last += 1
        note(f"notify {title}: {body} {list(map(str, actions[::2]))}")
        return dbus.UInt32(self.last)

    @dbus.service.signal(N, signature="us")
    def ActionInvoked(self, id, action):
        pass

    @dbus.service.signal(N, signature="us")
    def ActivationToken(self, id, token):
        pass

    @dbus.service.method(T, in_signature="s")
    def Click(self, action):
        self.ActivationToken(dbus.UInt32(self.last), f"token-{self.last}")
        self.ActionInvoked(dbus.UInt32(self.last), action)


W = "org.kde.StatusNotifierWatcher"


class Tray(dbus.service.Object):
    @dbus.service.method(W, in_signature="s", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, name, sender):
        note(f"tray {name if not name.startswith('/') else sender}")

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": 0, "RegisteredStatusNotifierItems": dbus.Array([], signature="s")}[name]

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": 0, "RegisteredStatusNotifierItems": dbus.Array([], signature="s")}


class Files(dbus.service.Object):
    """Answers for all file managers, although it isn't the default one."""

    @dbus.service.method(F, in_signature="ass")
    def ShowItems(self, uris, startup):
        note(f"wrong file manager: {uris[0]}")


DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
names = [dbus.service.BusName(n, bus) for n in ["org.freedesktop.portal.Desktop", N, F, W] if n not in sys.argv[1:]]
if PLEAMAR:
    names.append(dbus.service.BusName("org.freedesktop.impl.portal.desktop.pleamar", bus))
Desktop(bus, DESKTOP), Notifications(bus, "/org/freedesktop/Notifications"), Files(bus, "/org/freedesktop/FileManager1"), Tray(bus, "/StatusNotifierWatcher")
print("ready", flush=True)
GLib.MainLoop().run()
