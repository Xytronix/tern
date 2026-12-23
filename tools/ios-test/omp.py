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
    for _ in range(3):  # a loaded simulator can drop the first key
        typed(f"{work}/omp"); time.sleep(6)
        if "no such file" not in json.dumps(terminal()):
            break
        note("typed command arrived damaged", None, terminal())
        ctl("key Ctrl+l")

    def mic():
        found = [n for n in nodes(lambda n: "ictation" in str(n.get("name", "")) + str(n.get("description", ""))) if n.get("bounds")]
        return middle(found[-1]) if found else None
    for _ in range(60):
        if mic():
            break
        time.sleep(1)
    shot("20-omp"); (out / "omp.a11y.json").write_text(json.dumps(ctl("a11y")))
    note("omp offers its dictation button", bool(mic()), mic() or terminal()[:1])
    x, y = mic(); touch(f"tap {x} {y}"); time.sleep(4); shot("21-omp-recording")
    x, y = mic(); touch(f"tap {x} {y}"); time.sleep(5); shot("22-omp-transcript")
    got = [json.loads(l) for l in (out / "mock.log").read_text().splitlines() if "transcriptions" in l]
    text = json.dumps(ctl("tree"))
    note("omp receives the recording", bool(got) and got[-1]["samples"] > 16000, got)
    note("the transcript lands in omp's composer", "mock heard" in text, "text in the pane")
    mock.terminate()
