#!/usr/bin/python3
"""Tests the service from outside, on buses of its own: tests/service.py [folder with the programs]

Needs dbus-daemon, python3-dbus and python3-gi. Records nothing and leaves the desktop alone.
"""
import shutil, json, os, pathlib, re, signal, struct, subprocess, sys, tempfile, time

here = pathlib.Path(__file__).resolve().parent
bins = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else here.parent / "target/debug").resolve()
root = pathlib.Path(tempfile.mkdtemp(prefix="kinescope-test-"))
fake, videos = root / "fake", root / "home/Videos/Kinescope"
for d in (fake, root / "run", root / "home"):
    d.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_", "DBUS_", "WAYLAND_"))}
env |= {"HOME": str(root / "home"), "XDG_RUNTIME_DIR": str(root / "run"), "FAKE_DIR": str(fake), "KINESCOPE_ENGINE": str(root / "gpu-screen-recorder")}
# A camera that shows a test picture
env["KINESCOPE_CAMERA_INPUT"] = "-re -f lavfi -i testsrc2=size=320x180:rate=30"
# Writes down the sounds instead of playing them
env["KINESCOPE_SOUNDS"] = str(root / "sounds")
env["PATH"] = f"{root / 'bin'}:{env['PATH']}"
# With the real name, by which engines are recognized
shutil.copy(here / "fake-engine.py", root / "gpu-screen-recorder")
# The window's program only writes down what it was started for.
shutil.copytree(bins, root / "programs", ignore=lambda d, names: [n for n in names if n not in ("kinescope-cli", "kinescope-service")])
bins = root / "programs"
(bins / "kinescope").write_text('#!/bin/sh\necho "window $XDG_ACTIVATION_TOKEN $*" >> "$FAKE_DIR/desktop"\n')
(bins / "kinescope").chmod(0o755)
started = []


def bus(var):
    address = f"unix:path={root}/{var}"
    conf = root / f"{var}.conf"
    conf.write_text(f"""<busconfig><type>session</type><listen>{address}</listen><auth>EXTERNAL</auth>
        <policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>""")
    started.append(subprocess.Popen(["dbus-daemon", f"--config-file={conf}", "--nofork"], env=env))
    wait(lambda: (root / var).exists(), f"{var} is up")
    env[var] = address


def wait(what, name, seconds=10):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if what():
            return
        time.sleep(0.02)
    raise AssertionError(f"Waited too long: {name}\n{log.read_text() if log.exists() else ''}")


def cli(*args, ok=True, **kw):
    r = subprocess.run([bins / "kinescope-cli", *args], env=env, capture_output=True, text=True, timeout=40, **kw)
    assert (r.returncode == 0) == ok, f"{args}: {r.stdout}{r.stderr}\n{log.read_text()}"
    return (r.stdout + r.stderr).strip()


def state(which):
    return next(l.split(": ")[1].split(",")[0] for l in cli("status").splitlines() if l.startswith(which))


def starts():
    return [json.loads(l) for l in (fake / "starts").read_text().splitlines()] if (fake / "starts").exists() else []


def files(kind):
    return sorted((videos / kind).iterdir()) if (videos / kind).exists() else []


def login(method):
    r = subprocess.run(["dbus-send", f"--bus={env['DBUS_SYSTEM_BUS_ADDRESS']}", "--print-reply=literal", "--reply-timeout=15000", "--dest=org.freedesktop.login1",
                        "/org/freedesktop/login1", f"kinescope.Test.{method}"], env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return float(r.stdout.split()[-1]) if r.stdout.strip() else None


def desktop(*without):
    d = subprocess.Popen([sys.executable, here / "fake-desktop.py", *without], env=env, stdout=subprocess.PIPE)
    started.append(d)
    assert d.stdout.readline() == b"ready\n"


def on_desktop(path, method, *args):
    dest = "org.freedesktop.Notifications" if "Notifications" in path else "org.freedesktop.portal.Desktop"
    subprocess.run(["dbus-send", "--session", "--print-reply", f"--dest={dest}", path, f"kinescope.Test.{method}", *args], env=env, check=True, capture_output=True)


def press(id):
    on_desktop("/org/freedesktop/portal/desktop", "Press", f"string:{id}")


def happened():
    return (fake / "desktop").read_text() if (fake / "desktop").exists() else ""


def change(**settings):
    cli("settings", "set", input=json.dumps(json.loads(cli("settings")) | settings))


def ask(*what):
    r = subprocess.run(["dbus-send", "--session", "--print-reply=literal", "--dest=io.github.nykouu.Kinescope.Service", "/io/github/nykouu/Kinescope/Service", *what], env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


def keys():
    text = ask("org.freedesktop.DBus.Properties.Get", "string:io.github.nykouu.Kinescope.Service1", "string:Shortcuts").removeprefix("variant").strip()
    return json.loads(text) if text else None


def service():
    p = subprocess.Popen([bins / "kinescope-service"], env=env, stdout=log.open("a"), stderr=subprocess.STDOUT)
    started.append(p)
    wait(lambda: subprocess.run([bins / "kinescope-cli", "status"], env=env, capture_output=True).returncode == 0, "the service is up")
    return p


log = root / "log"
tests = []
test = lambda f: tests.append(f) or f


@test
def records_and_saves():
    out = cli("record", "start")
    path = pathlib.Path(out.removeprefix("Recording to "))
    assert path.parent == videos / "Recordings" and path.exists() and state("Recording") == "on"
    assert cli("record", "start") == out, "a second start changes nothing"
    assert cli("record", "stop") == f"Saved {path}" and state("Recording") == "off"
    assert cli("record", "stop") == "Nothing was being recorded"


@test
def the_screen_is_asked_for_once():
    for _ in range(3):
        cli("record", "start"), cli("record", "stop")
    assert (fake / "asked").read_text() == "asked\n"
    cli("choose-screen"), cli("record", "start"), cli("record", "stop")
    assert (fake / "asked").read_text() == "asked\n" * 2


@test
def pausing():
    assert "Nothing is being recorded" in cli("pause", ok=False)
    cli("record", "start"), cli("pause")
    assert state("Recording") == "paused"
    before = cli("status")
    time.sleep(1.2)
    assert cli("status") == before, "the clock stands still"
    cli("pause")
    assert state("Recording") == "on" and (fake / "paused").read_text().split() == ["True", "False"]
    cli("record", "stop")


@test
def replays():
    assert "not running" in cli("save", ok=False)
    cli("replay", "on")
    cli("save"), cli("save", "30")
    assert sorted(f.read_text() for f in files("Replays")) == ["30", "all"]
    assert all(re.match(r"Replay \d{4}-\d\d-\d\d \d\d-\d\d-\d\d( \(2\))?$", f.stem) for f in files("Replays"))
    cli("record", "start")
    assert state("Instant Replay") == state("Recording") == "on", "both at once"
    cli("record", "stop"), cli("replay", "off")


@test
def cancelling_is_not_retried():
    (fake / "cancel").touch()
    assert "No screen was chosen" in cli("record", "start", ok=False)
    time.sleep(1.5)
    assert len(starts()) == 1 and state("Recording") == "off"


@test
def a_failed_start_says_why():
    (fake / "fail-1").touch()
    assert "the display is not there yet" in cli("record", "start", ok=False)
    assert state("Recording") == "off"
    cli("record", "start"), cli("record", "stop")


@test
def a_picture_too_large_for_the_format():
    (fake / "wide").touch()
    out = cli("record", "start")
    assert "too large for H.264, so it is recorded as HEVC" in out and state("Recording") == "on"
    cli("record", "stop")
    assert (fake / "asked").read_text().split() == ["asked"], "only one question"
    cli("record", "start"), cli("record", "stop")
    assert [s["args"][s["args"].index("-k") + 1] for s in starts()] == ["h264", "hevc", "hevc"], "it remembers what fits"
    assert len(files("Recordings")) in (1, 2)
    # A graphics card without the others makes the picture smaller instead.
    (fake / "no-hevc").touch(), (fake / "no-av1").touch()
    cli("choose-screen")
    assert "made smaller, to 4096 pixels" in cli("replay", "on") and "-s" in starts()[-1]["args"]
    (fake / "wide").unlink()
    cli("choose-screen")
    wait(lambda: state("Instant Replay") == "on" and "-s" not in starts()[-1]["args"], "as chosen again")


@test
def a_format_the_card_does_not_have():
    (fake / "no-av1").touch()
    cli("format", "editing")
    assert "av1 is not supported" in cli("record", "start", ok=False), "not replaced in secret"


@test
def stopping_while_a_screen_is_being_chosen():
    (fake / "slow").touch()
    p = subprocess.Popen([bins / "kinescope-cli", "record", "start"], env=env, stderr=subprocess.PIPE, text=True)
    wait(starts, "the engine was started")
    assert state("Recording") == "starting"
    cli("record", "stop")
    assert "stopped before" in p.communicate(timeout=5)[1] and state("Recording") == "off"


@test
def a_crash_starts_it_again():
    cli("replay", "on")
    subprocess.run(["pkill", "-KILL", "-f", f"gpu-screen-recorder.*{root}"])
    wait(lambda: len(starts()) == 2 and state("Instant Replay") == "on", "it runs again")
    cli("replay", "off")


@test
def sleep_and_wake():
    cli("replay", "on"), cli("record", "start")
    took = login("Sleep")
    assert took < 2 and len(files("Recordings")) == 1, "the file was finished before sleep"
    assert state("Recording") == state("Instant Replay") == "waiting"
    assert subprocess.run(["pgrep", "-f", f"gpu-screen-recorder.*{root}"]).returncode == 1, "nothing runs during sleep"
    time.sleep(1)
    # The display needs a moment to come back.
    (fake / "fail-3").touch()
    login("Wake")
    wait(lambda: state("Recording") == state("Instant Replay") == "on", "both run again")
    assert len(files("Recordings")) == 2, "it goes on in a new file"
    assert (fake / "asked").read_text().count("asked") == 2, "no new questions, one for each at the start"
    # And once more, to see that the lock was taken again.
    assert login("Sleep") < 2
    login("Wake")
    wait(lambda: state("Recording") == "on", "it runs a third time")
    cli("record", "stop"), cli("replay", "off")


@test
def a_paused_recording_stays_paused_after_sleep():
    cli("record", "start"), cli("pause")
    login("Sleep"), login("Wake")
    wait(lambda: state("Recording") == "paused", "it is paused again")
    assert (fake / "paused").read_text().split() == ["True", "True"]
    cli("record", "stop")


@test
def sleep_can_end_it_and_save_first():
    s = json.loads(cli("settings"))
    s["sleep"] = {"resume": False, "save_replay_first": True}
    cli("settings", "set", input=json.dumps(s))
    cli("replay", "on")
    login("Sleep")
    assert len(files("Replays")) == 1
    login("Wake")
    wait(lambda: state("Instant Replay") == "off", "it stays off")
    assert len(starts()) == 1


@test
def starting_during_sleep_waits_for_the_wake():
    login("Sleep")
    p = subprocess.Popen([bins / "kinescope-cli", "record", "start"], env=env, stdout=subprocess.PIPE, text=True)
    wait(lambda: state("Recording") == "waiting", "it waits")
    assert not starts()
    login("Wake")
    assert "Recording to" in p.communicate(timeout=10)[0] and state("Recording") == "on"
    cli("record", "stop")


@test
def settings_apply_to_a_running_replay():
    cli("replay", "on")
    cli("format", "editing")
    wait(lambda: len(starts()) == 2 and state("Instant Replay") == "on", "it uses the new format")
    a = " ".join(starts()[1]["args"])
    assert "-c mp4 -k av1 -ac pcm_s24" in a and "✓ DaVinci Resolve (Free)" in cli("format")
    cli("settings", "set", input=cli("settings"))
    time.sleep(0.3)
    assert len(starts()) == 2, "the same settings change nothing"
    cli("settings", "set", input="nonsense", ok=False)


@test
def a_restarted_service_goes_on_with_replay():
    cli("replay", "on"), cli("record", "start")
    p = started[-1]
    p.send_signal(signal.SIGTERM)
    assert p.wait(10) == 0 and len(files("Recordings")) == 1, "the recording was finished"
    service()
    wait(lambda: state("Instant Replay") == "on", "replay is back")
    assert state("Recording") == "off"
    assert subprocess.run([bins / "kinescope-service"], env=env, capture_output=True).returncode == 1, "only one at a time"


@test
def an_update_while_it_runs():
    desktop()

    def update():
        shutil.copy(bins / "kinescope-service", bins / "new")
        (bins / "new").rename(bins / "kinescope-service")

    up = lambda: subprocess.run([bins / "kinescope-cli", "status"], env=env, capture_output=True).returncode == 0
    p, old = started[-2], lambda: (pathlib.Path(f"/proc/{p.pid}/exe").readlink().name.endswith("(deleted)"))
    update()
    assert old()
    wait(lambda: not old(), "it goes on with the new one", 15)
    wait(up, "it is back")
    cli("replay", "on"), cli("record", "start")
    update()
    time.sleep(11)
    assert old() and "Updated" not in happened(), "not during a recording"
    cli("record", "stop")
    wait(lambda: "Kinescope Was Updated" in happened(), "it asks, because of the replay")
    assert old() and state("Instant Replay") == "on"
    on_desktop("/org/freedesktop/Notifications", "Click", "string:default")
    wait(lambda: not old(), "it starts again")
    wait(up, "it is back")
    wait(lambda: state("Instant Replay") == "on", "with replay")


@test
def camera():
    frames = root / "run/kinescope/camera.frames"
    assert pathlib.Path(env["XDG_RUNTIME_DIR"]) == root / "run"
    helpers = lambda: subprocess.run(["pgrep", "-f", f"kinescope-service --camera {frames}"], capture_output=True, text=True).stdout.split()
    look = lambda: ask("io.github.nykouu.Kinescope.Service1.LookAtCamera")
    head = lambda: struct.unpack("10I", frames.read_bytes()[:40]) if frames.exists() else (0,) * 10
    settings = lambda **more: change(camera=json.loads(cli("settings"))["camera"] | more)
    assert "No camera is set up" in cli("camera", ok=False)
    # Somebody looks at the settings, but there is none.
    look(), time.sleep(0.5)
    assert "There is no camera" in look()
    (fake / "cameras").write_text("/dev/video9|320x180@30hz|mjpeg\n")
    wait(lambda: look() is not None and frames.exists(), "the camera runs, as it was plugged in", 12)
    assert oct(frames.stat().st_mode)[-3:] == "600", "nobody else may see it"
    assert look() == "", look()
    wait(lambda: head()[5] > 5, "there are pictures")
    assert head()[2:4] == (320, 180)
    wait(lambda: not frames.exists() and not helpers(), "nobody looks any more", 8)

    settings(on=True, size=40, x=0, y=500)
    time.sleep(0.5)
    assert not helpers(), "nothing uses it yet"
    cli("replay", "on")
    assert "frames" not in " ".join(starts()[-1]["args"]) and not helpers()
    cli("record", "start")
    assert starts()[-1]["args"][:2] == ["-w", f"portal|frames:{frames}"]
    wait(frames.exists, "it runs for the recording")
    wait(lambda: head()[5] > 0 and head()[6:9] == (400, 0, 500), "it is in its place")
    before = len(starts())
    settings(x=250, cut_out=True, mirror=True)
    wait(lambda: head()[7] == 250, "it moves")
    n = head()[5]
    wait(lambda: head()[5] > n + 2, "it goes on without the background")
    assert "hidden" in cli("camera")
    wait(lambda: not frames.exists() and not helpers(), "it is off")
    assert "shown" in cli("camera", "on")
    wait(frames.exists, "it is back")
    # It breaks, and gets going again.
    subprocess.run(["kill", "-9", *helpers()])
    wait(lambda: "Going on without the camera" in log.read_text(), "it says so")
    wait(lambda: len(helpers()) == 1 and 0 < head()[5] < 100, "it is back", 10)
    assert len(starts()) == before and state("Recording") == "on", "the recording never stopped"
    cli("record", "stop")
    wait(lambda: not frames.exists() and not helpers(), "it is off")
    settings(in_replays=True)
    wait(lambda: "frames" in " ".join(starts()[-1]["args"]) and frames.exists(), "replay starts again with it")
    # Without an engine, which would stay behind
    cli("replay", "off")
    wait(lambda: look() == "" and frames.exists() and len(helpers()) == 1, "only for the settings")
    started[-1].send_signal(signal.SIGKILL), started[-1].wait()
    wait(lambda: not helpers() and not frames.exists(), "it never outlives the service")


@test
def shortcuts():
    desktop()
    assert keys() is None and "register" not in happened(), "nothing is asked before it is wanted"
    change(shortcuts=True)
    wait(keys, "they are set up")
    assert keys() == {"overlay": "Alt+Z", "record": "Alt+F9", "save": "Alt+F10", "screenshot": "Alt+F7", "mic": "Alt+F6"}
    assert "register io.github.nykouu.Kinescope" in happened()
    press("mic")
    wait(lambda: json.loads(cli("settings"))["mic_muted"], "it is muted")
    press("screenshot")
    wait(lambda: (root / "home/Pictures/Kinescope").exists(), "there is a picture")
    press("record")
    wait(lambda: state("Recording") == "on", "it records")
    press("pause")
    wait(lambda: state("Recording") == "paused", "it is paused")
    press("pause")
    wait(lambda: state("Recording") == "on", "it goes on")
    press("record")
    wait(lambda: state("Recording") == "off" and len(files("Recordings")) == 1, "it is saved")
    configure = lambda: "true" in ask("io.github.nykouu.Kinescope.Service1.ConfigureShortcuts")
    assert configure() and "configure" in happened()
    wait(lambda: keys() == {"save": "Ctrl+F1"}, "other keys")
    # A problem is told, as there is nobody to answer to.
    press("save")
    wait(lambda: "not running" in happened(), "it says why")
    cli("replay", "on"), press("save")
    wait(lambda: len(files("Replays")) == 1, "the replay is saved")
    cli("replay", "off")
    change(shortcuts=False)
    wait(lambda: keys() is None, "they are gone")
    assert not configure()
    press("record")
    time.sleep(0.3)
    assert state("Recording") == "off"


@test
def shortcuts_with_a_very_quick_desktop():
    desktop()
    (fake / "quick").touch()
    (fake / "old").touch()
    change(shortcuts=True)
    wait(keys, "they are set up")
    assert "false" in ask("io.github.nykouu.Kinescope.Service1.ConfigureShortcuts"), "this one has no dialog"


@test
def shortcuts_that_are_refused_or_impossible():
    desktop()
    (fake / "refuse").touch()
    change(shortcuts=True)
    wait(lambda: "shortcuts were not allowed" in happened(), "it says so")
    assert keys() is None
    started[-1].kill(), started[-1].wait()
    desktop("org.freedesktop.portal.Desktop")
    change(shortcuts=False), time.sleep(0.5), change(shortcuts=True)
    wait(lambda: "can't set up shortcuts" in happened(), "it says what to do")
    cli("record", "start"), cli("record", "stop")


@test
def shortcuts_of_pleamar():
    file = root / "home/.config/pleamar/keys.conf"
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text("bind Super+q close\n")
    desktop("pleamar")
    change(shortcuts=True)
    wait(keys, "they are set up")
    usual = {"overlay": "Alt+Z", "record": "Alt+F9", "pause": "Alt+F8", "save": "Alt+F10", "screenshot": "Alt+F7", "mic": "Alt+F6"}
    assert keys() == usual
    assert "false" in ask("io.github.nykouu.Kinescope.Service1.ConfigureShortcuts"), "it has no dialog, whatever it says"
    # A command that was given keys, as Flamingo's settings write it
    file.write_text("bind Super+q close\nbind Super+F10  launch /usr/bin/kinescope-cli save  # custom: Clip\n")
    wait(lambda: keys() == usual | {"save": "Super+F10"}, "the new keys are shown")
    assert happened().count("bind") == 1
    # Its own way for the shortcuts of apps
    file.write_text("bind Super+F10 launch kinescope-cli save\nshortcut mic Ctrl+m\n")
    wait(lambda: keys() == usual | {"save": "Super+F10", "mic": "Ctrl+M"}, "it asked again")
    press("mic")
    wait(lambda: json.loads(cli("settings"))["mic_muted"], "they work")
    # Put away while its settings wait for keys
    file.write_text("")
    time.sleep(1.5)
    assert keys()["save"] == "Super+F10"
    file.write_text("shortcut mic Ctrl+m\n")
    wait(lambda: keys() == usual | {"mic": "Ctrl+M"}, "back to the usual ones")
    # Also without those that the desktop sets up
    change(shortcuts=False)
    wait(lambda: keys() is None, "they are gone")
    file.write_text("bind Super+F9 launch kinescope-cli record\n")
    wait(lambda: keys() == {"record": "Super+F9"}, "the command still has them")


@test
def shortcuts_come_back_with_the_desktop():
    change(shortcuts=True)
    p = started[-1]
    p.terminate(), p.wait(10)
    # Like a login: the service is there first.
    service()
    time.sleep(0.5)
    desktop()
    wait(keys, "it kept trying")
    started[-1].kill(), started[-1].wait()
    wait(lambda: keys() is None, "they are gone with the desktop")
    desktop()
    wait(keys, "they are back")
    assert "not" not in happened()


@test
def notifications():
    desktop()
    cli("record", "start")
    path = pathlib.Path(cli("record", "stop").removeprefix("Saved "))
    wait(lambda: f"notify Recording Saved: {path.name}" in happened(), "it is shown")
    on_desktop("/org/freedesktop/Notifications", "Click", "string:default")
    wait(lambda: f"window token-1 --edit {path}\n" in happened(), "a click opens it in the editor")
    assert "open " not in happened()
    path = pathlib.Path(cli("screenshot").removeprefix("Saved "))
    wait(lambda: f"notify Screenshot Saved: {path.name}" in happened(), "it is shown")
    on_desktop("/org/freedesktop/Notifications", "Click", "string:default")
    wait(lambda: f"open {path.parent}\n" in happened(), "a picture is nothing for the editor")
    cli("record", "start")
    path = pathlib.Path(cli("record", "stop").removeprefix("Saved "))
    wait(lambda: f"notify Recording Saved: {path.name}" in happened(), "it is shown")
    on_desktop("/org/freedesktop/Notifications", "Click", "string:show")
    wait(lambda: f"open {path.parent}\n" in happened(), "the button opens the folder in the default file manager")
    assert "wrong file manager" not in happened()
    # A window that is gone cannot be in front, whatever it said last.
    ask("io.github.nykouu.Kinescope.Service1.SetWatched", "boolean:true")
    cli("record", "start"), cli("record", "stop")
    wait(lambda: happened().count("notify") == 4, "it is shown again")
    change(notifications=False)
    cli("record", "start"), cli("record", "stop")
    time.sleep(0.3)
    assert happened().count("notify") == 4


@test
def sounds():
    heard = lambda: (root / "sounds").read_text().split() if (root / "sounds").exists() else []
    token = root / "home/.local/state/kinescope/screen-recording"
    [f.unlink(missing_ok=True) for f in (root / "sounds", token)]
    desktop()
    # The desktop asks for the screen first: only then does it begin.
    cli("record", "start")
    wait(lambda: heard() == ["Start"], "it began")
    cli("record", "start"), cli("pause"), cli("pause")
    assert heard() == ["Start"], "it was running already"
    cli("record", "stop")
    wait(lambda: heard() == ["Start", "Stop"], "it ended")
    cli("record", "stop")
    cli("replay", "on"), cli("save")
    wait(lambda: heard() == ["Start", "Stop", "Saved"], "the replay is saved")
    cli("replay", "off")
    # Now the screen is known, so the sound comes before the engine and isn't in the recording.
    assert str(token) in starts()[0]["args"]
    token.write_text("known")
    (root / "sounds").unlink()
    before = len(starts())
    cli("record", "start")
    assert heard() == ["Start"] and len(starts()) == before + 1
    # Sleep ends the engine, but not what was asked for.
    login("Sleep"), login("Wake")
    wait(lambda: state("Recording") == "on", "it goes on")
    assert heard() == ["Start"]
    cli("record", "stop")
    wait(lambda: heard() == ["Start", "Stop"], "it ended")
    change(sounds=False)
    cli("record", "start"), cli("record", "stop"), cli("replay", "on"), cli("save"), cli("replay", "off")
    time.sleep(0.2)
    assert heard() == ["Start", "Stop"], "switched off"


@test
def starting_at_login():
    entry = root / "home/.config/autostart/io.github.nykouu.Kinescope.Service.desktop"
    assert cli("login") == "Starting at login is off" and not entry.exists()
    assert cli("login", "on") == cli("login") == "Starting at login is on"
    assert f'Exec="{bins}/kinescope-service"' in entry.read_text()
    subprocess.run(["desktop-file-validate", entry], check=True)
    assert cli("login", "off") == cli("login", "off") == "Starting at login is off" and not entry.exists()


def game(**env_):
    p = subprocess.Popen(["sleep", "60"], env=env | env_)
    started.append(p)
    time.sleep(0.05)
    return p


@test
def clips_go_to_the_folder_of_their_game():
    steam = root / "home/.local/share/Steam/steamapps"
    library = root / "home/games"
    (library / "steamapps").mkdir(parents=True), steam.mkdir(parents=True)
    (steam / "libraryfolders.vdf").write_text(f'"libraryfolders"\n{{\n\t"1"\n\t{{\n\t\t"path"\t\t"{library}"\n\t}}\n}}\n')
    (library / "steamapps/appmanifest_440.acf").write_text('"AppState"\n{\n\t"appid"\t\t"440"\n\t"name"\t\t"Team Fortress 2: Classic"\n}\n')
    tf2 = game(SteamAppId="440", SteamGameId="440")
    cli("replay", "on"), cli("record", "start")
    saved = pathlib.Path(cli("save").removeprefix("Saved "))
    assert saved.parent == videos / "Replays/Team Fortress 2 Classic" and saved.exists()
    # It counts what was played, not what runs at the end.
    tf2.kill(), tf2.wait()
    assert pathlib.Path(cli("record", "stop").removeprefix("Saved ")).parent == videos / "Recordings/Team Fortress 2 Classic"
    lutris = game(LUTRIS_GAME_UUID="1", GAME_NAME="osu!")
    cli("save")
    assert len(files("Replays/osu!")) == 1
    change(game_folders=False)
    cli("save")
    assert len([f for f in files("Replays") if f.is_file()]) == 1
    lutris.kill(), lutris.wait()
    change(game_folders=True), cli("save")
    assert len([f for f in files("Replays") if f.is_file()]) == 2, "without a game it stays at the top"
    cli("replay", "off")


@test
def streaming():
    assert "stream key from Twitch first" in cli("stream", "start", ok=False)
    assert cli("stream", "key", "twitch", input=" SECRET123\n") == "The key is saved"
    keys = root / "home/.config/kinescope/stream-keys.json"
    assert keys.stat().st_mode & 0o777 == 0o600 and "SECRET123" not in cli("settings")
    cli("record", "start")
    assert cli("stream", "start") == "Live on Twitch" and state("Stream") == state("Recording") == "on"
    s = starts()[-1]
    assert s["address"].startswith("rtmps://") and s["address"].endswith("/app/SECRET123") and "SECRET" not in " ".join(s["args"])
    assert "-a default_output|default_input" in " ".join(s["args"]), "one track with everything"
    cli("mic", "off")
    wait(lambda: (fake / "volumes").exists() and (fake / "volumes").read_text() == "100,0\n" * 2, "both are told")
    cli("mic", "on")
    # The connection goes away, and comes back.
    (fake / "offline").touch()
    wait(lambda: state("Stream") == "waiting", "it noticed")
    assert state("Recording") == "on"
    (fake / "offline").unlink()
    wait(lambda: state("Stream") == "on", "it is back", 15)
    login("Sleep"), login("Wake")
    wait(lambda: state("Recording") == "on", "the recording goes on")
    assert state("Stream") == "off", "but nobody is on air by surprise"
    cli("record", "stop")
    (fake / "offline").touch()
    said = cli("stream", "start", ok=False)
    assert "Connection refused" in said and "SECRET" not in said and "SECRET" not in log.read_text()
    change(stream={"site": "custom", "server": "http://x"})
    assert "rtmp://" in cli("stream", "start", ok=False)


@test
def volumes():
    cli("replay", "on"), cli("record", "start")
    cli("volume", "desktop", "50"), cli("volume", "2", "150%")
    wait(lambda: (fake / "volumes").exists() and (fake / "volumes").read_text().split() == ["50,100"] * 2 + ["50,150"] * 2, "both are told")
    assert len(starts()) == 2, "without starting again"
    cli("record", "stop"), cli("record", "start")
    assert "name:Desktop|volume:50|default_output" in starts()[-1]["args"] and "name:Microphone|volume:150|default_input" in starts()[-1]["args"]
    assert "0 to 200" in cli("volume", "1", "900", ok=False) and "no such track" in cli("volume", "x", "5", ok=False)
    # An engine that doesn't know volumes still has to keep the microphone silent.
    cli("record", "stop"), (fake / "old").touch(), cli("mic", "off")
    cli("record", "start")
    a = " ".join(starts()[-1]["args"])
    assert "volume:" not in a and "default_input" not in a and "default_output" in a
    cli("record", "stop"), cli("replay", "off")
    assert "newest version" in cli("stream", "start", ok=False) or "stream key" in cli("stream", "start", ok=False)


@test
def screenshots():
    desktop()
    path = pathlib.Path(cli("screenshot").removeprefix("Saved "))
    assert path.parent == root / "home/Pictures/Kinescope" and path.suffix == ".png" and path.exists()
    wait(lambda: "notify Screenshot Saved" in happened(), "it is shown")
    g = game(LUTRIS_GAME_UUID="1", GAME_NAME="osu!")
    change(picture="jpg")
    path = pathlib.Path(cli("screenshot").removeprefix("Saved "))
    assert path.parent.name == "osu!" and path.suffix == ".jpg"
    g.kill(), g.wait(), (fake / "cancel").touch()
    assert "No screen was chosen" in cli("screenshot", ok=False)


@test
def replay_only_in_games():
    s = json.loads(cli("settings"))
    change(replay=s["replay"] | {"only_in_games": True}, games=[{"name": "Chess", "replay": False}, {"name": "osu!", "seconds": 45, "fps": 120}])
    time.sleep(0.2)
    assert "Starts with the next game" in cli("replay", "on") and state("Instant Replay") == "waiting" and not starts()
    assert "Starts with the next game" in cli("save", ok=False)
    g = game(LUTRIS_GAME_UUID="1", GAME_NAME="osu!")
    wait(lambda: state("Instant Replay") == "on", "it starts with the game")
    a = " ".join(starts()[-1]["args"])
    assert "-r 45 " in a and "-f 120 " in a
    cli("save")
    chess = game(LUTRIS_GAME_UUID="2", GAME_NAME="Chess")
    wait(lambda: state("Instant Replay") == "waiting", "not in this one")
    chess.kill(), chess.wait()
    wait(lambda: state("Instant Replay") == "on", "it goes on")
    login("Sleep"), login("Wake")
    wait(lambda: state("Instant Replay") == "on", "also after sleep")
    g.kill(), g.wait()
    time.sleep(1)
    assert state("Instant Replay") == "on", "there is time to save the end"
    change(replay=s["replay"] | {"only_in_games": False})
    n = len(starts())
    time.sleep(0.5)
    assert state("Instant Replay") == "on"
    # A restarted service waits as well.
    change(replay=s["replay"] | {"only_in_games": True})
    p = next(p for p in reversed(started) if "kinescope-service" in str(p.args))
    p.terminate(), p.wait(10), service()
    wait(lambda: state("Instant Replay") == "waiting", "it waits for a game")
    cli("replay", "off")
    assert state("Instant Replay") == "off"


@test
def replay_makes_room_for_others():
    # The real ones, except for what they say
    def program(name):
        path = root / "bin" / name
        path.parent.mkdir(exist_ok=True)
        if not path.exists():
            shutil.copy(shutil.which("sleep"), path)
        started.append(subprocess.Popen([path, "60"], env=env))
        return started[-1]

    def end(p):
        p.kill(), p.wait()

    log_ = root / "home/.config/obs-studio/logs/2026-12-26 12-00-00.txt"
    log_.parent.mkdir(parents=True)
    line = lambda what: log_.open("a").write(f"12:00:00.000: ==== {what} ===============================================\n")
    line("Recording Start")
    cli("replay", "on")
    replay = lambda: state("Instant Replay")
    obs = program("obs")
    time.sleep(5)
    assert replay() == "on", "only when asked for"
    s = json.loads(cli("settings"))
    change(replay=s["replay"] | {"yields": True})
    wait(lambda: replay() == "waiting", "it makes room")
    assert "OBS is recording" in cli("save", ok=False)
    line("Recording Stop")
    wait(lambda: replay() == "on", "it goes on")
    line("Streaming Start")
    wait(lambda: replay() == "waiting", "for a stream as well")
    end(obs)
    wait(lambda: replay() == "on", "OBS crashed")
    other = program("gpu-screen-recorder")
    wait(lambda: replay() == "waiting", "another recorder", 15)
    end(other)
    wait(lambda: replay() == "on", "its end")
    # Discord shares the screen, which counts only when asked for.
    node = lambda id, class_, client: {"id": id, "type": "PipeWire:Interface:Node", "info": {"state": "running", "props": {"media.class": class_, "client.id": client}}}
    (fake / "graph").write_text(json.dumps([
        node(1, "Stream/Output/Video", 9), node(2, "Stream/Input/Video", 3),
        {"id": 3, "type": "PipeWire:Interface:Client", "info": {"props": {"application.name": "Discord"}}},
        {"id": 4, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 1, "input-node-id": 2}},
    ]))
    (root / "bin/pw-dump").write_text(f"#!/bin/sh\ncat {fake}/graph\n")
    (root / "bin/pw-dump").chmod(0o755)
    time.sleep(10)
    assert replay() == "on", "sharing doesn't count"
    change(replay=s["replay"] | {"yields": True, "yields_to_sharing": True})
    wait(lambda: replay() == "waiting", "now it does", 15)
    assert "Discord is capturing" in cli("save", ok=False)
    change(replay=s["replay"] | {"yields": True})
    wait(lambda: replay() == "on", "and not any more")
    # Its own engines don't count, and neither does its own recording.
    cli("record", "start"), time.sleep(9)
    assert replay() == "on"
    cli("record", "stop")


@test
def tray_icon():
    desktop()
    assert "tray" not in happened(), "only for those who want it"
    cli("tray", "on")
    wait(lambda: "tray " in happened(), "it is there")
    item = [l for l in happened().splitlines() if l.startswith("tray ")][-1].split()[1]

    def to_item(*what):
        r = subprocess.run(["dbus-send", "--session", "--print-reply", f"--dest={item}", *what], env=env, capture_output=True, text=True)
        return r.stdout if r.returncode == 0 else ""

    def dot():
        return "kinescope-tray-recording-symbolic" in to_item("/StatusNotifierItem", "org.freedesktop.DBus.Properties.Get", "string:org.kde.StatusNotifierItem", "string:IconName")

    def choose(label):
        layout = to_item("/MenuBar", "com.canonical.dbusmenu.GetLayout", "int32:0", "int32:-1", "array:string:label")
        ids = dict((name, i) for i, name in re.findall(r"int32 (\d+)\s+array \[\s+dict entry\(\s+string \"label\"\s+variant\s+string \"([^\"]+)\"", layout))
        to_item("/MenuBar", "com.canonical.dbusmenu.Event", f"int32:{ids[label]}", "string:clicked", "variant:int32:0", "uint32:0")

    assert not dot()
    choose("Start Recording")
    wait(lambda: state("Recording") == "on" and dot(), "a red dot while recording")
    choose("Pause Recording")
    wait(lambda: state("Recording") == "paused" and not dot(), "none while paused")
    choose("Stop Recording")
    wait(lambda: state("Recording") == "off", "it is saved")
    choose("Instant Replay")
    wait(lambda: state("Instant Replay") == "on" and dot(), "a red dot while a replay is kept")
    assert json.loads(cli("settings"))["replay"]["on"]
    choose("Save Replay")
    wait(lambda: len(files("Replays")) == 1, "saved from the menu")
    choose("Instant Replay")
    wait(lambda: state("Instant Replay") == "off" and not dot(), "and gone again")
    choose("Mute Microphone")
    wait(lambda: json.loads(cli("settings"))["mic_muted"], "it is muted")
    cli("tray", "off")
    wait(lambda: not to_item("/StatusNotifierItem", "org.freedesktop.DBus.Peer.Ping"), "it is gone")


@test
def a_tray_that_comes_later_or_never():
    desktop("org.kde.StatusNotifierWatcher")
    cli("tray", "on")
    wait(lambda: "shows no tray icons" in happened(), "it says so")
    started[-1].kill(), started[-1].wait()
    (fake / "desktop").unlink()
    desktop()
    wait(lambda: "tray " in happened(), "it appears")


@test
def names_of_ones_own():
    change(names="{game} - {kind} {date}")
    g = game(LUTRIS_GAME_UUID="1", GAME_NAME="osu!")
    day = time.strftime("%Y-%m-%d")
    cli("replay", "on")
    assert pathlib.Path(cli("save").removeprefix("Saved ")).relative_to(videos) == pathlib.Path(f"Replays/osu!/osu! - Replay {day}.mp4")
    assert pathlib.Path(cli("save").removeprefix("Saved ")).name == f"osu! - Replay {day} (2).mp4", "nothing is overwritten"
    cli("record", "start")
    assert pathlib.Path(cli("record", "stop").removeprefix("Saved ")).name == f"osu! - Recording {day}.mp4"
    g.kill(), g.wait()
    assert pathlib.Path(cli("screenshot").removeprefix("Saved ")).name == f"Screenshot {day}.png", "no gap without a game"
    cli("replay", "off")


def clean():
    for d in (fake, root / "home"):
        subprocess.run(["rm", "-rf", d])
        d.mkdir()


failed = 0
try:
    bus("DBUS_SESSION_BUS_ADDRESS"), bus("DBUS_SYSTEM_BUS_ADDRESS")
    l = subprocess.Popen([sys.executable, here / "fake-login.py"], env=env, stdout=subprocess.PIPE)
    started.append(l)
    assert l.stdout.readline() == b"ready\n"
    only = sys.argv[2:]
    for t in tests:
        if only and t.__name__ not in only:
            continue
        clean()
        log.write_text("")
        n = len(started)
        begin = time.monotonic()
        try:
            service()
            time.sleep(0.1)
            t()
            assert "panicked" not in log.read_text(), log.read_text()
            print(f"ok    {t.__name__} ({time.monotonic() - begin:.1f} s)")
        except Exception as e:
            failed += 1
            print(f"FAIL  {t.__name__}: {type(e).__name__} {e}")
        for p in reversed(started[n:]):
            p.terminate()
            p.wait(10)
finally:
    for p in reversed(started):
        p.kill()
    subprocess.run(["rm", "-rf", root])
print(f"{failed} failed" if failed else "All passed")
sys.exit(failed > 0)
