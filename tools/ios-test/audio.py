# Run by drive.py: the setting, the permission and the microphone.


def dictate():
    """A real finger on the probe's Dictate button."""
    box = button_box()
    touch(f"tap {box[0]} {box[1]}")


def nodes(want):
    """The accessibility nodes `want` accepts, in points."""
    spots = []

    def walk(node):
        if isinstance(node, dict):
            if "role" in node and want(node):
                spots.append(node)
            for child in node.values():
                walk(child)
        elif isinstance(node, list):
            for child in node:
                walk(child)
    walk(ctl("a11y"))
    return spots


def middle(node):
    x, y, w, h = node["bounds"]
    # On the iPad the window starts below the status bar; touches count from the screen's top.
    return round(x + w / 2, 1), round(y + h / 2 + (32 if name.startswith("ipad") else 0), 1)


def button_box():
    found = [n for n in nodes(lambda n: n.get("name") == "Dictate") if n.get("bounds")]
    if not found:
        raise RuntimeError("no Dictate button in the accessibility tree")
    return middle(found[-1])


def setting(on):
    """Turns Remote dictation on or off by its switch; returns what it was."""
    ctl("prefs agents"); ctl("wait 1200")
    def row():
        found = [n for n in nodes(lambda n: "Remote dictation" in str(n.get("name")) and {"checked", "unchecked"} & set(n.get("states", [])))]
        if not found:
            raise RuntimeError("no Remote dictation switch")
        return found[0]
    height = json.loads(json.dumps(ctl("a11y"))).get("bounds", [0, 0, 0, 800])[3]
    for _ in range(12):
        x, y = middle(row())
        if 120 < y < height - 120:
            break
        ctl(f"move {x} {height / 2}"); ctl(f"wheel 0 {200 if y > height / 2 else -200}"); ctl("wait 400")
    was = "checked" in row()["states"]
    # The iPad's Settings sheet has another origin than its terminal: try both.
    for up in (0, 32) if name.startswith("ipad") else (0,):
        if ("checked" in row()["states"]) != on:
            touch(f"tap {x} {y - 32 + up if name.startswith('ipad') else y}"); ctl("wait 600")
    if ("checked" in row()["states"]) != on:
        raise RuntimeError(f"the switch did not turn {'on' if on else 'off'}")
    shot(f"setting-{'on' if on else 'off'}")
    ctl("prefs close"); ctl("wait 700")
    return was


def record(seconds, stop="button"):
    n = len(heard()); dictate()
    opened = until("mic-open", n, lambda e: e["what"] == "mic-open")
    if opened.get("error"):
        return opened, None
    time.sleep(seconds)
    dictate() if stop == "button" else tell("close")
    return opened, until("mic-close", n, lambda e: e["what"] in ("mic-close", "mic-ended"))


@section("an open without a gesture is refused")
def _():
    if plain:
        return
    n = len(heard()); tell("open")
    entry = until("the refusal", n, lambda e: e["what"] == "mic-open")
    note("setting off: an open is refused", "Remote dictation" in (entry.get("error") or ""), entry)


@section("switches Remote dictation on")
def _():
    if plain:
        return
    was = setting(True)
    note("Remote dictation is off by default", not was, f"checked before the first change: {was}")
    note("Remote dictation switches on", setting(True), "read back after reopening Settings")


@section("needs a gesture")
def _():
    if plain:
        return
    n = len(heard()); tell("open")
    entry = until("the refusal", n, lambda e: e["what"] == "mic-open")
    note("setting on, no gesture: refused", "Hold a push-to-talk" in (entry.get("error") or ""), entry)


@section("permission prompt, denied")
def _():
    if plain:
        return
    n = len(heard()); dictate(); time.sleep(2); shot("10-permission-prompt")
    asked = until("ask-open", n, lambda e: e["what"] == "ask-open")
    touch("alert Don\u2019t Allow")
    entry = until("the denial", n, lambda e: e["what"] == "mic-open"); shot("11-denied")
    note("prompt appears; Don't Allow is reported", "Allow microphone access" in (entry.get("error") or ""), entry)


def again():
    """Relaunches the app after a privacy change (iOS ends it) and reopens the pane."""
    global pid
    pid = launch(); time.sleep(10); ctl("wait 1500")
    shot("relaunched")
    if not nodes(lambda n: n.get("name") == "Dictate"):
        raise RuntimeError("the probe's pane did not come back")


@section("permission prompt, allowed")
def _():
    if plain:
        return
    sim("privacy", udid, "reset", "microphone", BUNDLE); again()
    n = len(heard()); dictate(); time.sleep(2); shot("12-permission-prompt-again")
    touch("alert Allow")
    entry = until("the open", n, lambda e: e["what"] == "mic-open"); shot("13-recording")
    note("Allow starts the recording", not entry.get("error"), entry)
    audio = until("audio", n, lambda e: e["what"] == "first-audio")
    note("samples arrive", True, audio)
    dictate()
    entry = until("mic-close", n, lambda e: e["what"] in ("mic-close", "mic-ended")); shot("14-stopped")
    note("second press stops it; last samples precede the answer", entry["what"] == "mic-close" and entry["samples"] > 0, entry)


@section("recording length")
def _():
    if plain:
        return
    opened, closed = record(4, stop="command")
    note("a 4 s recording delivers about its length", bool(closed) and closed["samples"] > 16000 * 3, closed or opened)
    n = len(heard()); time.sleep(2)
    note("nothing arrives after the stop", not [e for e in heard(n) if e["what"] == "first-audio"], heard(n))


@section("access revoked in iOS Settings")
def _():
    if plain:
        return
    sim("privacy", udid, "revoke", "microphone", BUNDLE); again()
    n = len(heard()); dictate()
    entry = until("the refusal", n, lambda e: e["what"] == "mic-open"); shot("14b-revoked")
    note("revoked access: refused without a prompt", "iOS Settings" in (entry.get("error") or ""), entry)
    sim("privacy", udid, "grant", "microphone", BUNDLE); again()
    n = len(heard()); dictate()
    entry = until("the open", n, lambda e: e["what"] == "mic-open")
    note("granted access: records without a prompt", not entry.get("error"), entry)
    dictate(); until("mic-close", n, lambda e: e["what"] in ("mic-close", "mic-ended"))


@section("app in the background")
def _():
    if plain:
        return
    n = len(heard()); dictate()
    until("audio", n, lambda e: e["what"] == "first-audio")
    touch("home"); time.sleep(30); shot("15-background")
    ended = [e for e in heard(n) if e["what"] in ("mic-ended", "mic-close")]
    tell("count"); count = until("the count", n, lambda e: e["what"] == "count")
    note("the background ends a recording", bool(ended), {"ended within 30 s": ended, "samples so far": count["samples"]})
    touch("front"); time.sleep(10); shot("15b-front-again")
    note("back in front after 10 s", None, [e for e in heard(n) if e["what"] in ("mic-ended", "mic-close", "audio-endpoints")])
    if not [e for e in heard(n) if e["what"] in ("mic-ended", "mic-close")]:
        dictate(); until("the stop", n, lambda e: e["what"] in ("mic-ended", "mic-close"))


@section("first press after the background")
def _():
    if plain:
        return
    touch("home"); time.sleep(12); touch("front"); time.sleep(10)
    n = len(heard()); dictate()
    first = until("the first answer", n, lambda e: e["what"] == "mic-open"); time.sleep(1)
    note("the first press after coming back records", not first.get("error"), {"press": first, "endpoints": [e for e in heard(n) if e["what"] == "audio-endpoints"]})
    m = len(heard()); dictate()
    if first.get("error"):
        second = until("the second answer", m, lambda e: e["what"] == "mic-open")
        note("the second press records", not second.get("error"), second)
        m = len(heard()); dictate()
    until("the stop", m, lambda e: e["what"] in ("mic-close", "mic-ended"))


@section("setting switched off mid-recording")
def _():
    if plain:
        return
    n = len(heard()); dictate()
    until("audio", n, lambda e: e["what"] == "first-audio")
    setting(False)
    entry = until("the end", n, lambda e: e["what"] in ("mic-ended", "mic-close"))
    note("switching the setting off ends a recording", True, entry)
    setting(True)


@section("live call")
def _():
    n = len(heard()); tell("offer")
    entry = until("the offer's answer", n, lambda e: e["what"] == "reply" and e["body"].get("r") == "live-offer", 40)
    note("main: a live call has no iOS endpoint" if plain else "a live call offer is answered",
         bool(entry["body"].get("error")) == plain, entry); shot("16-live")
    tell("live-close")


@section("host disconnects")
def _():
    if plain:
        return
    n = len(heard()); dictate()
    until("audio", n, lambda e: e["what"] == "first-audio")
    serving.kill(); time.sleep(12); shot("17-host-gone")
    ended = [e for e in heard(n) if e["what"] in ("mic-ended", "mic-close")]
    note("a lost host ends the recording on the host's side", bool(ended), ended)
    logs = sim("spawn", udid, "log", "show", "--last", "1m", "--style", "compact", "--predicate",
               'process == "Tern" OR process == "mediaserverd" OR process == "audiomxd"', check=False)
    (out / "audio-session.log").write_text(logs[-400000:])
    note("app survives the lost host", alive(pid), "pid alive")


@section("the pane comes back with the host")
def _():
    if plain:
        return
    serve(); time.sleep(20); shot("18-host-back")
    note("the pane comes back with the host", bool(nodes(lambda n: n.get("name") == "Dictate")), "Dictate button shown again")



def terminal():
    return [str(n.get("value")) for n in nodes(lambda n: n.get("name") == "Terminal")]


@section("a finished program's shell stays clean")
def _():
    # The program ends while its viewer is away; the first touch after makes the viewer active again.
    if plain:
        return
    tell("quit"); time.sleep(3); before = terminal()
    touch("tap 200 420"); time.sleep(2); after = terminal(); shot("19-after-exit")
    note("no protocol text is typed into the shell", "tsp;e;" not in json.dumps(after), {"before the touch": before, "after": after})
    ctl("key Ctrl+c"); time.sleep(1)


exec((here / "omp.py").read_text())
