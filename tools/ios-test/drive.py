#!/usr/bin/env python3
"""Drives Tern in an iOS simulator against a throwaway host on this machine.

    drive.py APP HOST_TERN UDID OUT NAME XCTESTRUN [--main]
"""
import getpass, json, os, pathlib, plistlib, re, socket, subprocess, sys, time, traceback

app, host_tern, udid, out, name, xctestrun = sys.argv[1:7]
plain = "--main" in sys.argv
out = pathlib.Path(out, name).resolve(); out.mkdir(parents=True, exist_ok=True)
here = pathlib.Path(__file__).resolve().parent
BUNDLE = "so.stencil.tern"
PORT = 18376
work = pathlib.Path("/tmp/th-" + name); work.mkdir(exist_ok=True)
results = []


def sh(*args, check=True, env=None, timeout=240):
    done = subprocess.run(args, text=True, capture_output=True, env=env, timeout=timeout)
    if check and done.returncode:
        raise RuntimeError(f"{args[:4]}: {done.stdout[-1500:]} {done.stderr[-1500:]}")
    return done.stdout


def sim(*args, **more):
    return sh("xcrun", "simctl", *args, **more)


def note(check, ok, evidence=""):
    results.append({"check": check, "result": {True: "pass", False: "FAIL", None: "info"}[ok], "evidence": str(evidence)[:900]})
    print(json.dumps(results[-1]), flush=True)
    (out / "results.json").write_text(json.dumps(results, indent=1))


def shot(label):
    sim("io", udid, "screenshot", str(out / f"{label}.png"), check=False)


class Control:
    def __init__(self):
        for _ in range(240):
            try:
                self.s = socket.create_connection(("127.0.0.1", 18399), 2); break
            except OSError:
                time.sleep(0.5)
        else:
            raise RuntimeError("no control endpoint")
        self.s.settimeout(90)
        self.f = self.s.makefile("r")

    def __call__(self, line, must=True):
        self.s.sendall((line + "\n").encode())
        text = self.f.readline()
        with open(out / "control.log", "a") as log:
            log.write(f"> {line}\n< {text[:3000]}\n")
        if not text:
            raise RuntimeError(f"control closed after {line!r}")
        reply = json.loads(text)
        if must and not reply.get("ok"):
            raise RuntimeError(f"{line}: {reply.get('error')}")
        return reply


ctl = None


def launch():
    global ctl
    sim("terminate", udid, BUNDLE, check=False)
    env = {**os.environ, "SIMCTL_CHILD_TERN_DEVICE_KEY": str(work / "key"), "SIMCTL_CHILD_STENCIL_LOG": "info,tern=debug,omp_voice=debug,stencil_platform=debug"}
    for attempt in range(4):
        try:
            text = sim("launch", f"--stdout={out}/app.out", f"--stderr={out}/app.err", udid, BUNDLE, "--control", "18399", env=env)
            break
        except (RuntimeError, subprocess.TimeoutExpired) as error:
            print(f"launch {attempt + 1}, load {os.getloadavg()}: {error}", flush=True)
            shot(f"launch-refused-{attempt + 1}")
            why = sim("spawn", udid, "log", "show", "--last", "5m", "--style", "compact", "--predicate",
                      'eventMessage CONTAINS "so.stencil.tern"', check=False)
            (out / f"launch-refused-{attempt + 1}.log").write_text(why[-300000:])
            if attempt == 3:
                raise
            time.sleep(30)
    ctl = Control()
    return int(text.rsplit(":", 1)[1])


def alive(pid):
    try:
        os.kill(pid, 0); return True
    except OSError:
        return False


touches = 0


def start_touch():
    """Starts the XCUITest that touches the screen for us."""
    plan = plistlib.loads(pathlib.Path(xctestrun).read_bytes())
    targets = [t for c in plan["TestConfigurations"] for t in c["TestTargets"]] if "TestConfigurations" in plan \
        else [t for k, t in plan.items() if not k.startswith("__")]
    for target in targets:
        for key in ("EnvironmentVariables", "TestingEnvironmentVariables"):
            target.setdefault(key, {})["TOUCH_DIR"] = str(work)
    mine = pathlib.Path(xctestrun).with_name(f"touch-{name}.xctestrun")
    mine.write_bytes(plistlib.dumps(plan))
    subprocess.Popen(["xcodebuild", "test-without-building", "-xctestrun", str(mine), "-destination", f"id={udid}"],
                     stdout=open(out / "touch.log", "w"), stderr=subprocess.STDOUT)
    touch("front", seconds=300)


def touch(what, check=True, seconds=90):
    """A real UIKit touch, or a tap on a system alert's button."""
    global touches
    with open(work / "in", "a") as lines:
        lines.write(what + "\n")
    answer = work / f"out.{touches}"
    touches += 1
    end = time.time() + seconds
    while not answer.exists():
        if time.time() > end:
            raise RuntimeError(f"touch {what!r} went unanswered")
        time.sleep(0.05)
    said = answer.read_text()
    if check and not said.startswith("ok"):
        raise RuntimeError(f"touch {what!r}: {said}")
    return said


def heard(since=0):
    path = work / "probe.log"
    return [json.loads(line) for line in path.read_text().splitlines()][since:] if path.exists() else []


def until(what, since, want, seconds=25):
    end = time.time() + seconds
    while time.time() < end:
        for entry in heard(since):
            if want(entry):
                return entry
        time.sleep(0.2)
    raise RuntimeError(f"waited {seconds}s for {what}; heard {json.dumps(heard(since))[-900:]}")


def tell(line):
    with open(work / "probe.cmd", "a") as commands:
        commands.write(line + "\n")


def typed(line):
    """Taps the pane for its keys and types a command there."""
    touch("tap 200 420"); ctl("wait 900")
    ctl(f'type "{line}"'); ctl("key Enter")


def section(title):
    def wrap(run):
        try:
            run()
        except Exception as error:
            shot("failed-" + re.sub(r"\W+", "-", title)[:40])
            note(title, False, f"{type(error).__name__}: {error}")
            (out / "errors.log").open("a").write(f"== {title}\n{traceback.format_exc()}\n")
    return wrap


# A throwaway host: its own state, daemon, key and shell.
subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", str(work / "key")], input="y\n", text=True, check=False)
os.chmod(work / "key", 0o600)
(work / "authorized_keys").write_text((work / "key.pub").read_text())
(work / "probe").write_text(f"#!/bin/sh\nPROBE_LOG={work}/probe.log PROBE_CMD={work}/probe.cmd exec python3 {here}/probe.py\n")
os.chmod(work / "probe", 0o755)
host_env = {**os.environ, "TERN_CONFIG_DIR": str(work / "server"), "TERN_DAEMON_SOCKET": str(work / "d.sock"), "SHELL": "/bin/zsh"}
for secret in [k for k in host_env if "TOKEN" in k or k.startswith(("ACTIONS_", "GITHUB_"))]:
    del host_env[secret]
serving = None


def serve():
    global serving
    serving = subprocess.Popen([host_tern, "remote", "serve", "--user", "--listen", f"127.0.0.1:{PORT}", "--relay", "none", "--no-stun", "--no-portmap",
                                "--authorized-keys", str(work / "authorized_keys")], env=host_env, stdout=open(work / "serve.out", "a"), stderr=open(work / "serve.err", "a"))
    time.sleep(3)
    if serving.poll() is not None:
        raise RuntimeError((work / "serve.err").read_text()[-900:])


info = plistlib.loads(pathlib.Path(app, "Info.plist").read_bytes())
note("Info.plist microphone text", bool(info.get("NSMicrophoneUsageDescription")), info.get("NSMicrophoneUsageDescription"))
note("Info.plist background modes", None, info.get("UIBackgroundModes"))
for _ in range(40):  # a booted simulator indexes for minutes on a small runner
    if os.getloadavg()[0] < 12:
        break
    time.sleep(15)
print("load before the install", os.getloadavg(), flush=True)
sim("uninstall", udid, BUNDLE, check=False)
sim("install", udid, app)
sim("privacy", udid, "reset", "microphone", BUNDLE, check=False)
pid = launch()


@section("launches and stays up")
def _():
    time.sleep(8); shot("01-launch")
    note("launches and stays up", alive(pid), f"pid alive after 8 s, state {json.dumps(ctl('state'))[:300]}")


@section("Remote dictation setting")
def _():
    ctl("prefs agents"); ctl("wait 1200")
    tree = json.dumps(ctl("tree"))
    (out / "prefs-tree.json").write_text(tree)
    (out / "prefs.dump.json").write_text(json.dumps(ctl("dump")))
    (out / "prefs.a11y.json").write_text(json.dumps(ctl("a11y")))
    shot("02-settings-agents")
    note("Remote dictation row present", ("Remote dictation" in tree) != plain, "row text in the Agents page tree")
    ctl("prefs search remote dictation", must=False); ctl("wait 900", must=False); shot("03-settings-search")
    (out / "prefs-search.a11y.json").write_text(json.dumps(ctl("a11y")))
    ctl("prefs close", must=False)


@section("connects to a host")
def _():
    serve()
    ctl(f"remote add {getpass.getuser()}@127.0.0.1:{PORT}"); ctl("wait 900"); shot("04-add-host")
    ctl("key Enter"); time.sleep(5); shot("05-host-key")
    (out / "trust.a11y.json").write_text(json.dumps(ctl("a11y")))
    ctl("key Enter"); time.sleep(8); shot("06-connected")
    state = json.dumps(ctl("state")); (out / "state-connected.json").write_text(state)
    log = (work / "serve.err").read_text()
    note("connects to a host", " logged in" in log, log[-300:].replace(getpass.getuser(), "user"))


@section("probe runs in the remote pane")
def _():
    start_touch()
    note("notification permission alert", None, touch("alert Don\u2019t Allow", check=False))
    shot("06b-terminal")
    typed(f"{work}/probe")
    if plain:
        entry = until("audio-endpoints", 0, lambda e: e["what"] in ("audio-endpoints", "hello"))
        time.sleep(3); shot("07-probe")
        offered = [e for e in heard() if e["what"] == "audio-endpoints" and e["endpoints"]]
        note("main: no iOS viewer is offered for audio", not offered, offered or entry)
        return
    entry = until("audio-endpoints", 0, lambda e: e["what"] == "audio-endpoints" and e["endpoints"])
    time.sleep(1); shot("07-probe")
    note("viewer offered as an audio endpoint", True, entry)
    note("offered for microphone streams", any(entry["mic"]) != plain, entry["mic"])


(out / "probe.a11y.json").write_text(json.dumps(ctl("a11y", must=False)))
exec((here / ("short.py" if "--short" in sys.argv else "audio.py")).read_text())

(out / "app-alive.txt").write_text(str(alive(pid)))
(work / "in").open("a").write("quit\n")
for path in ("probe.log", "serve.err", "serve.out"):
    if (work / path).exists():
        (out / path).write_text((work / path).read_text().replace(getpass.getuser(), "user"))
container = sim("get_app_container", udid, BUNDLE, "data", check=False).strip()
if container:
    sh("sh", "-c", f'find "{container}" -name "*.log" -exec cp {{}} "{out}/" \\;', check=False)
crashes = pathlib.Path.home() / "Library/Logs/DiagnosticReports"
found = [p for p in crashes.glob("*") if re.match(r"(?i)tern", p.name)] if crashes.exists() else []
for p in found:
    (out / p.name).write_bytes(p.read_bytes())
note("no crash reports", not found, [p.name for p in found])
if serving:
    serving.terminate()
sys.exit(any(r["result"] == "FAIL" for r in results))
