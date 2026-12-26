#!/usr/bin/python3
"""Stands in for systemd-logind in tests. Like the real one, it holds back sleep until the locks are let go."""
import os, sys, time
import dbus, dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

I = "org.freedesktop.login1.Manager"


class Login(dbus.service.Object):
    lock = None

    @dbus.service.method(I, in_signature="ssss", out_signature="h")
    def Inhibit(self, what, who, why, mode):
        assert (what, mode) == ("sleep", "delay")
        self.lock, theirs = os.pipe()
        os.set_blocking(self.lock, False)
        fd = dbus.types.UnixFd(theirs)
        os.close(theirs)
        return fd

    @dbus.service.signal(I, signature="b")
    def PrepareForSleep(self, start):
        pass

    @dbus.service.method("kinescope.Test", out_signature="d", async_callbacks=("done", "failed"))
    def Sleep(self, done, failed):
        """Answers with the seconds it took until the computer could sleep."""
        start = time.monotonic()
        self.PrepareForSleep(True)

        def check():
            try:
                if os.read(self.lock, 1) == b"":
                    done(time.monotonic() - start)
                    return False
            except BlockingIOError:
                pass
            return True

        GLib.timeout_add(10, check)

    @dbus.service.method("kinescope.Test")
    def Wake(self):
        self.PrepareForSleep(False)


DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
name = dbus.service.BusName("org.freedesktop.login1", bus)
Login(bus, "/org/freedesktop/login1")
print("ready", flush=True)
GLib.MainLoop().run()
