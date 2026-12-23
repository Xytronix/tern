# Run by drive.py --short in place of audio.py: the companion omp's dictation alone.
exec((here / "audio.py").read_text().split('@section("an open without')[0])


def terminal():
    return [str(n.get("value")) for n in nodes(lambda n: n.get("name") == "Terminal")]


def again():
    global pid
    pid = launch(); time.sleep(10); ctl("wait 1500")


if not plain:
    setting(True)
    sim("privacy", udid, "grant", "microphone", BUNDLE); again()
    exec((here / "omp.py").read_text())
