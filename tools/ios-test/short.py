# Run by drive.py --short in place of audio.py: a program ending as its viewer returns, then omp.
exec((here / "audio.py").read_text().split('@section("an open without')[0])


def terminal():
    return [str(n.get("value")) for n in nodes(lambda n: n.get("name") == "Terminal")]


def again():
    global pid
    pid = launch(); time.sleep(10); ctl("wait 1500")


@section("a program ending as its viewer returns")
def _():
    leaks = []
    for round_ in range(5):
        if round_:
            typed(f"{work}/probe"); time.sleep(3)
        again()  # a new connection: nobody has typed in the pane yet
        tell("quit"); touch("tap 200 420"); time.sleep(4)
        text = json.dumps(terminal()); leaks.append("tsp;e;" in text)
        if leaks[-1]:
            shot(f"leak-{round_}")
            (out / f"leak-{round_}.txt").write_text(text)
        ctl("key Ctrl+c"); ctl("wait 600"); ctl("key Ctrl+c"); time.sleep(3)
    note("no protocol text reaches the shell", not any(leaks), leaks)


if not plain:
    setting(True)
    sim("privacy", udid, "grant", "microphone", BUNDLE); again()
    exec((here / "omp.py").read_text())
