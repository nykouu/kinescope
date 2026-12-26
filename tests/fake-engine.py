#!/usr/bin/python3
"""Stands in for GPU Screen Recorder in tests: same arguments, control socket and exit codes, but no screen.

FAKE_DIR holds a log of every start, and switches the test can flip:
  fail-N     the next N starts fail
  cancel     as if somebody closed the question about the screen
  wide       the picture is too large for H.264
  no-X       the graphics card has no video format X
  slow       takes a second to start, like a person choosing a screen
"""
import json, os, signal, socket, sys, time

if "--help" in sys.argv:
    print("[-ac aac|opus|flac|mp3|ac3|pcm_s16|pcm_s24]")
    sys.exit(1)

LISTS = {
    "--list-monitors": "HDMI-A-2|2560x1440\nDP-3|2560x1440",
    "--list-audio-devices": "default_output|Default output\ndefault_input|Default input\nalsa_input.usb|USB Microphone",
    "--list-application-audio": "Discord\nFirefox",
}
if len(sys.argv) == 2 and sys.argv[1] in LISTS:
    print(LISTS[sys.argv[1]])
    sys.exit()

args = {k: v for k, v in zip(sys.argv[1::2], sys.argv[2::2])}
here = os.environ["FAKE_DIR"]
replay = "-r" in args
with open(f"{here}/starts", "a") as f:
    f.write(json.dumps({"replay": replay, "args": sys.argv[1:]}) + "\n")

token = args.get("-portal-session-token-filepath")
if token:
    with open(f"{here}/asked", "a") as f:
        f.write("" if os.path.exists(token) else "asked\n")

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
        open(reply["data"], "w").write("clip")
    elif name == "set-paused" and not replay:
        paused.append(data)
        open(f"{here}/paused", "a").write(f"{data}\n")
    else:
        reply = {"id": request["id"], "result": "error", "data": f"unknown request name '{name}'"}
    client.sendall((json.dumps(reply) + "\n").encode())
os.remove(args["-ipc"])
