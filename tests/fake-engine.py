#!/usr/bin/python3
"""Stands in for GPU Screen Recorder in tests: same arguments, control socket and exit codes, but no screen.

FAKE_DIR holds a log of every start, and switches the test can flip:
  fail-N     the next N starts fail
  cancel     as if somebody closed the question about the screen
  wide       the picture is too large for H.264
  no-X       the graphics card has no video format X
  old        an engine from before streams and volumes
  offline    the stream has nobody to connect to
  slow       takes a second to start, like a person choosing a screen
"""
import json, os, pathlib, signal, socket, sys, time

if "--help" in sys.argv:
    if not os.path.exists(os.environ.get("FAKE_DIR", "") + "/old"):
        print("volume:<percent> in -a, frames:<file> in -w, set-volumes in the control socket, -o env:GSR_OUTPUT")
    print("[-ac aac|opus|flac|mp3|ac3|pcm_s16|pcm_s24]")
    sys.exit(1)

LISTS = {
    "--list-v4l2-devices": pathlib.Path(os.environ.get("FAKE_DIR", ""), "cameras"),
    "--list-monitors": "HDMI-A-2|2560x1440\nDP-3|2560x1440",
    "--list-audio-devices": "default_output|Default output\ndefault_input|Default input\nalsa_input.usb|USB Microphone",
    "--list-application-audio": "Discord\nFirefox",
}
if len(sys.argv) == 2 and sys.argv[1] in LISTS:
    what = LISTS[sys.argv[1]]
    print(what if isinstance(what, str) else what.read_text() if what.exists() else "")
    sys.exit()

args = {k: v for k, v in zip(sys.argv[1::2], sys.argv[2::2])}
here = os.environ["FAKE_DIR"]
replay = "-r" in args
stream = args.get("-o") == "env:GSR_OUTPUT"
if stream:
    args["-o"] = f"{here}/stream"
with open(f"{here}/starts", "a") as f:
    f.write(json.dumps({"replay": replay, "args": sys.argv[1:], "address": os.environ.get("GSR_OUTPUT")}) + "\n")

token = args.get("-portal-session-token-filepath")
if token:
    with open(f"{here}/asked", "a") as f:
        f.write("" if os.path.exists(token) else "asked\n")

if args["-o"].endswith((".png", ".jpg")):
    if os.path.exists(f"{here}/cancel"):
        sys.exit(60)
    if token:
        open(token, "w").write("chosen")
    open(args["-o"], "w").write("picture")
    sys.exit()

# Like the real one: it listens before it has started, but answers later.
server = socket.socket(socket.AF_UNIX)
server.bind(args["-ipc"])
server.listen(8)

for name in os.listdir(here):
    if name.startswith("fail-"):
        left = int(name[5:]) - 1
        os.rename(f"{here}/{name}", f"{here}/fail-{left}") if left else os.remove(f"{here}/{name}")
        print("gsr error: the display is not there yet", file=sys.stderr)
        sys.exit(51)
video = args["-k"]
if token:
    with open(token, "w") as f:
        f.write("chosen")
if os.path.exists(f"{here}/no-{video}"):
    print(f"gsr error: {video} is not supported", file=sys.stderr)
    sys.exit(54)
if os.path.exists(f"{here}/wide") and video == "h264" and "-s" not in args:
    print("gsr error: The max resolution for video codec h264 is 4096x4096 while you are trying to capture at resolution 4530x1440. Change", file=sys.stderr)
    sys.exit(53)
if os.path.exists(f"{here}/cancel"):
    sys.exit(60)
if os.path.exists(f"{here}/slow"):
    time.sleep(1)

if stream and os.path.exists(f"{here}/offline"):
    print(f"gsr error: Could not open '{os.environ['GSR_OUTPUT']}': Connection refused", file=sys.stderr)
    sys.exit(1)

stop = False
paused = []


def ctrl_c(*_):
    global stop
    stop = True


signal.signal(signal.SIGINT, ctrl_c)
if not replay:
    open(args["-o"], "w").write("video")
server.settimeout(0.05)
n = 0
while not stop:
    if stream and os.path.exists(f"{here}/offline"):
        print("gsr error: the connection to the stream was lost", file=sys.stderr)
        os.remove(args["-ipc"])
        sys.exit(3)
    try:
        client, _ = server.accept()
    except TimeoutError:
        continue
    client.settimeout(None)
    line = client.makefile().readline()
    if not line:
        continue
    request = json.loads(line)
    reply = {"id": request["id"], "result": "ok"}
    name, data = request["name"], request.get("data")
    if name == "save-replay" and replay:
        n += 1
        reply["data"] = f"{args['-o']}/Replay {os.getpid()} {n} {(data or {}).get('seconds', 'all')}.{args['-c']}"
        open(reply["data"], "w").write(str((data or {}).get("seconds", "all")))
    elif name == "set-volumes" and not os.path.exists(f"{here}/old"):
        open(f"{here}/volumes", "a").write(f"{data}\n")
    elif name == "set-paused" and not replay:
        paused.append(data)
        open(f"{here}/paused", "a").write(f"{data}\n")
    else:
        reply = {"id": request["id"], "result": "error", "data": f"unknown request name '{name}'"}
    client.sendall((json.dumps(reply) + "\n").encode())
os.remove(args["-ipc"])
