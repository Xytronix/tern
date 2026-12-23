#!/usr/bin/env python3
"""A program for a remote Tern pane that asks the viewer for its microphone.

Speaks the Tern Surface Protocol: a Dictate button (`dictation.toggle`) opens
and closes a `mic-stream`. Lines appended to $PROBE_CMD drive it without a
gesture (`open`, `close`, `offer`, `live-close`). Everything heard is logged to
$PROBE_LOG, one JSON object per line; audio only as sample counts and levels.
"""
import base64, json, os, re, select, sys, termios, time, tty

LOG = open(os.environ["PROBE_LOG"], "a", buffering=1)
CMD = os.environ["PROBE_CMD"]
open(CMD, "a").close()
state = {"n": 0, "stream": None, "endpoint": None, "samples": 0, "after_close": 0, "closing": False,
         "peak": 0.0, "frame": 1, "call": None}


def log(what, **more):
    LOG.write(json.dumps({"t": round(time.time(), 3), "what": what, **more}) + "\n")


def send(verb, body):
    os.write(1, f"\x1b_tsp;{verb};{json.dumps(body)}\x1b\\".encode())


def show(text):
    state["frame"] += 1
    send("f", {"sf": "mic", "s": state["frame"], "ops": [["set", "status", {"text": text}]]})


def mic_open(why):
    state["n"] += 1
    state.update(stream=f"m{state['n']}", samples=0, after_close=0, closing=False, peak=0.0)
    log("ask-open", stream=state["stream"], why=why, endpoint=state["endpoint"])
    send("q", {"q": "mic-open", "stream": state["stream"], "endpoint": state["endpoint"] or "", "rate": 16000})
    show("opening")


def mic_close(why):
    state["closing"] = True
    log("ask-close", stream=state["stream"], why=why, samples=state["samples"])
    send("q", {"q": "mic-close", "stream": state["stream"]})


def heard(verb, body):
    if verb == "r":
        kind = body.get("r")
        if kind == "hello":
            log("hello", features=body.get("features"))
        elif kind == "mic-open":
            log("mic-open", **{k: v for k, v in body.items() if k != "r"})
            if body.get("error"):
                state["stream"] = None
            show(body.get("error") or "recording")
        elif kind == "mic-close":
            log("mic-close", samples=state["samples"], after_close=state["after_close"], peak=state["peak"],
                error=body.get("error"))
            show(f"stopped, {state['samples']} samples")
            state["stream"] = None
        else:
            body.pop("sdp", None)
            log("reply", body=body)
        return
    ev = body.get("ev")
    if ev == "audio-endpoints":
        state["endpoint"] = body.get("active")
        log("audio-endpoints", endpoints=len(body.get("endpoints") or []), active=body.get("active"),
            mic=[e.get("mic") for e in body.get("endpoints") or []], remote=body.get("remote"))
    elif ev == "mic-audio":
        n = len(base64.b64decode(body["pcm"])) // 2
        if not state["samples"]:
            log("first-audio", stream=body["stream"], samples=n)
        state["samples"] += n
        state["peak"] = max(state["peak"], body.get("level") or 0.0)
        if state["closing"]:
            state["after_close"] += n
    elif ev == "mic-ended":
        log("mic-ended", stream=body.get("stream"), error=body.get("error"), samples=state["samples"])
        state["stream"] = None
        show(body.get("error") or "ended")
    elif ev == "action" and body.get("act") == "dictation.toggle":
        log("gesture")
        mic_close("button") if state["stream"] else mic_open("button")
    elif ev == "live-levels":
        state["levels"] = state.get("levels", 0) + 1
    elif ev in ("ack", "resize", "visible"):
        pass
    else:
        log("event", body=body)


def command(line):
    if line == "open":
        mic_open("no gesture")
    elif line == "close":
        mic_close("command")
    elif line == "offer":
        state["call"] = f"c{time.time()}"
        log("ask-offer")
        send("q", {"q": "live-offer", "call": state["call"], "endpoint": state["endpoint"] or ""})
    elif line == "live-close":
        send("q", {"q": "live-close", "call": state["call"]})
    elif line.startswith("live-mute "):
        send("q", {"q": "live-mute", "call": state["call"], "muted": line.endswith("on")})
    elif line == "count":
        log("count", samples=state["samples"], stream=state["stream"], levels=state.get("levels", 0))
    elif line.startswith("exec "):
        send("x", {"id": "mic"})
        termios.tcsetattr(0, termios.TCSADRAIN, saved)
        os.execv("/bin/sh", ["/bin/sh", line[5:]])
    elif line == "quit":
        raise SystemExit


saved = termios.tcgetattr(0)
tty.setraw(0)
try:
    os.write(1, b"\x1b[2J\x1b[H")
    send("q", {"q": "hello", "v": [1], "app": "mic-probe", "features": ["mic-stream", "live-audio"]})
    send("o", {"id": "mic", "mode": "screen", "title": "mic-probe", "font": "sans", "closable": True})
    send("f", {"sf": "mic", "s": 1, "ops": [["add", "main", "mic", None, {"id": "main", "k": "col", "p": {"gap": "lg"}, "c": [
        {"id": "status", "k": "text", "p": {"text": "ready"}},
        {"id": "go", "k": "button", "p": {"text": "Dictate", "variant": "primary",
                                          "actions": {"click": "dictation.toggle"}}}]}]]})
    log("start")
    buffer, at = b"", 0
    while True:
        ready, _, _ = select.select([0], [], [], 0.05)
        if ready:
            data = os.read(0, 65536)
            if not data:
                log("eof")
                break
            buffer += data
            if b"\x03" in data and b"\x1b_" not in buffer:
                break
            while (found := re.search(rb"\x1b_tsp;(\w);(.*?)\x1b\\", buffer, re.S)):
                buffer = buffer[found.end():]
                try:
                    heard(found[1].decode(), json.loads(found[2]))
                except ValueError as error:
                    log("bad", error=str(error))
        with open(CMD) as commands:
            commands.seek(at)
            for line in commands.read().splitlines():
                log("command", line=line)
                command(line.strip())
            at = commands.tell()
finally:
    log("end", stream=state["stream"], samples=state["samples"])
    send("x", {"id": "mic"})
    termios.tcsetattr(0, termios.TCSADRAIN, saved)
