# Run by drive.py after audio.py: the companion omp's own dictation button.


@section("omp dictation")
def _():
    source = os.environ.get("OMP_SOURCE")
    if plain or not source:
        return
    agent = work / "agent"; agent.mkdir(exist_ok=True)
    (agent / "models.yml").write_text("""providers:
   mock:
      baseUrl: http://127.0.0.1:18080/v1
      apiKey: throwaway
      api: openai-completions
      models:
         - id: mock-chat
           name: Mock
           reasoning: false
           input: [text]
           contextWindow: 32000
           maxTokens: 1000
         - id: mock-stt
           name: Mock transcription
           api: openai-transcriptions
           kind: stt
""")
    (agent / "config.yml").write_text("""setupVersion: 3
startup:
   setupWizard: false
stt:
   enabled: true
modelRoles:
   default: mock/mock-chat
   dictation: mock/mock-stt
""")
    mock = subprocess.Popen([sys.executable, str(here / "mock.py"), str(out / "mock.log")])
    project = work / "project"; project.mkdir(exist_ok=True)
    (work / "omp").write_text(f"#!/bin/sh\ncd {project}\nHOME={work}/home PI_CODING_AGENT_DIR={agent} exec {os.environ['BUN']} {source}/packages/coding-agent/src/cli.ts\n")
    (work / "home").mkdir(exist_ok=True)
    os.chmod(work / "omp", 0o755)
    # omp takes the probe's place in the pane, so no shell comes between them.
    if heard()[-1]["what"] == "end":  # the probe quit: from its shell, past any text the touch types there
        touch("tap 200 420"); time.sleep(2); ctl("key Ctrl+c"); time.sleep(1); typed(f"{work}/omp"); time.sleep(8)
    else:
        tell(f"exec {work}/omp"); time.sleep(8)

    def mic():
        found = [n for n in nodes(lambda n: re.search("dictation|(stop|finish).*record|record.*stop", str(n.get("name", "")) + str(n.get("description", "")), re.I)) if n.get("bounds")]
        return middle(found[-1]) if found else None
    for _ in range(60):
        if mic():
            break
        time.sleep(1)
    shot("20-omp"); (out / "omp.a11y.json").write_text(json.dumps(ctl("a11y")))
    note("omp offers its dictation button", bool(mic()), mic() or terminal()[:1])
    x, y = mic(); touch(f"tap {x} {y}"); time.sleep(5); shot("21-omp-recording")
    (out / "omp-recording.a11y.json").write_text(json.dumps(ctl("a11y")))
    # While it records the button may name itself otherwise; it stays at the composer's right end.
    spot = mic() or middle([n for n in nodes(lambda n: n.get("role") == "Group" and n.get("bounds") and n["bounds"][0] > 180 and 380 < n["bounds"][1] < 500)][-1])
    note("omp's stop button", None, spot)
    x, y = spot; touch(f"tap {x} {y}"); time.sleep(8); shot("22-omp-transcript")
    got = [json.loads(l) for l in (out / "mock.log").read_text().splitlines() if "transcriptions" in l]
    text = json.dumps(ctl("tree")) + json.dumps(ctl("a11y"))
    note("omp receives the recording", bool(got) and got[-1]["samples"] > 16000, got)
    note("the transcript lands in omp's composer", "mock heard" in text, "text in the pane")
    # Leaves omp while it records: what does the user see on return?
    if not mic():
        ctl("key Enter"); time.sleep(8)
    if mic():
        x, y = mic(); touch(f"tap {x} {y}"); time.sleep(5); shot("23-omp-recording-again")
        touch("home"); time.sleep(12); touch("front"); time.sleep(6); shot("24-omp-after-background")
        (out / "omp-after-background.a11y.json").write_text(json.dumps(ctl("a11y")))
        note("omp after the background (see the screenshot)", None, mic())
    else:
        note("omp after the background", None, "not tested: no dictation button after the transcript")
    mock.terminate()
