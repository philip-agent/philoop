"""Create, measure and replay Seven Steps Offshore from the checkout root."""

import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

import numpy as np
import airlathe as ep
from airlathe import audio


HERE = Path(__file__).resolve().parent
BACKGROUND = getattr(subprocess, "CREATE_NO_WINDOW", 0)
PROJECTS = HERE / "generated"
OUT = HERE.parents[1] / "artifacts/local/trial"
STORE = ".airlathe/trial"
RATE = 48000
STEP = 6000  # 120 bpm, sixteenth notes
BAR = 14 * STEP
LENGTH = BAR * 8 + RATE * 2


def prepare():
    build = OUT / "build"
    build.mkdir(exist_ok=True, parents=True)
    PROJECTS.mkdir(exist_ok=True)
    shutil.copyfile(HERE / "voices.py", PROJECTS / "voices.py")
    # Pin the exact bytes used by each snapshot even if GCC changes later.
    module = build / "gain.clap"
    flags = ["-Wl,--no-insert-timestamp"] if sys.platform == "win32" else []
    subprocess.run(["gcc", "-std=c11", "-shared", "-fPIC", "-O2", *flags,
                    "-o", module, "tests/fixture.clap.c"], check=True, creationflags=BACKGROUND)
    digest = hashlib.sha256(module.read_bytes()).hexdigest()
    pinned = OUT / f"{digest}.clap"
    shutil.copyfile(module, pinned)
    p = ep.probe(pinned)
    assert p["binary_sha256"] == digest
    assert p["id"] == "org.endpin.gain" and p["state"]
    print(p["id"], p["version"], p["binary_sha256"], p["params"]["41"])

    # A short scrape made at half the project rate to exercise sample playback.
    t = np.arange(2400) / 24000
    noise = np.random.default_rng(15).normal(size=len(t))
    brush = np.diff(noise, prepend=0) * (1 - np.exp(-600 * t)) * np.exp(-49 * t)
    audio.write(PROJECTS / "brush.wav", brush[None] / np.max(abs(brush)), 24000, pcm16=True)
    return p


def arrange(probe, syncopated):
    nodes = {"grain": {"op": "sample", "files": {"audio": "brush.wav"}}}
    for name in ("kick", "bass", "brush", "tines"):
        nodes[name] = {"op": "python", "source": "voices.py", "function": "strike",
                       "events": [], "params": {"voice": name}}
    nodes["brush"]["inputs"] = {"grain": "grain"}

    # Dm9 / G6 / Cmaj9 / Am11. The second pass answers in a higher register.
    harmony = [(38, (65, 69, 72, 76)), (31, (64, 67, 71, 74)),
               (36, (64, 67, 71, 74)), (33, (60, 64, 67, 74))]
    for bar, (root, chord) in enumerate(harmony * 2):
        def hit(voice, step, length, level, pitch=0, pan=0):
            swing = 560 if syncopated and step % 2 else 0
            nodes[voice]["events"].append({
                "frame": bar * BAR + step * STEP + swing, "length": round(length * STEP),
                "amp": level, "pitch": pitch, "pan": pan})

        for step in ([0, 6, 11] if syncopated else [0, 6, 10]):
            hit("kick", step, 3, 0.34 if step == 0 else 0.24)
        hit("bass", 0, 5, 0.21, root)
        hit("bass", 6, 3.5, 0.16, root + 7)
        hit("bass", 10, 3, 0.14, root + 12)
        if bar != 6:
            for step in ([2, 3, 5, 8, 9, 12, 13] if syncopated else [2, 4, 8, 12]):
                level = 0.075 if step % 2 else 0.18
                hit("brush", step, 1, level, pan=0.43 if step % 2 else -0.32)
        steps = (0, 3, 5, 8, 12) if syncopated else (0, 2, 6, 8, 10)
        for i, step in enumerate(steps):
            if bar == 7 and i >= 2:
                break
            tone = chord[(0, 2, 1, 3, 2)[i]]
            if syncopated and i == 2:
                tone = chord[0] + 12
            if bar >= 4 and i in (1, 4):
                tone += 12
            hit("tines", step, 10, 0.155 if i == 0 else 0.11, tone, (-1)**i * 0.46)

    nodes["wake"] = {
        "op": "python", "source": "voices.py", "function": "foam",
        "inputs": {"dry": "tines"}, "params": {"frames": STEP * 3},
        "automation": {"send": {"mode": "linear", "points": [
            [0, 0.22], [BAR * 3, 0.92], [BAR * 4, 0.28], [BAR * 7, 1.2]]}}}
    nodes["deck"] = {"op": "mix", "inputs": {v: v for v in
                     ("kick", "bass", "brush", "tines", "wake")}}
    nodes["mix"] = {"op": "plugin", "path": probe["path"], "index": probe["index"],
                    "binary_sha256": probe["binary_sha256"], "inputs": {"audio": "deck"},
                    "params": {"41": 1.0}}
    return {"version": 1, "rate": RATE, "frames": LENGTH, "seed": 103,
            "nodes": nodes, "output": "mix"}


def verify():
    runs = json.loads((OUT / "runs.json").read_text())
    for name, manifest in runs.items():
        old = ep.open_run(manifest)
        new = ep.render(old.project, store=STORE, fresh=True)
        assert ep.load(old.project) == ep.load(new.project)
        nodes = ep.load(old.project)["nodes"]
        for node in nodes:
            assert audio.compare(old.audio(node), new.audio(node))["equal"], (name, node)
        assert old.state("mix") is not None
        assert old.state("mix") == new.state("mix")
        print(name, len(nodes), "signals and native state matched fresh render")


def compose():
    probe = prepare()
    for variant in ("a", "b"):
        ep.save(arrange(probe, variant == "b"), PROJECTS / f"{variant}.json")
    a, b = ep.batch([PROJECTS / "a.json", PROJECTS / "b.json"], jobs=2, store=STORE)
    for node in ("bass", "tines", "mix"):
        difference = audio.compare(a.audio(node), b.audio(node))
        print("A vs B", node, difference)
        assert difference["equal"] == (node == "bass")

    # Set CLAP gain from the observed stereo peak, reserving 2.5 dB of headroom.
    peak = float(np.max(np.abs(b.audio("mix"))))
    gain = 10 ** (-2.5 / 20) / peak
    limits = probe["params"]["41"]
    assert limits["min"] <= gain <= limits["max"]
    print("gain", gain)
    c = ep.load(PROJECTS / "b.json")
    c["nodes"]["mix"]["params"]["41"] = gain
    ep.save(c, PROJECTS / "c.json")
    revised = ep.render(PROJECTS / "c.json", store=STORE)
    assert audio.compare(b.audio("deck"), revised.audio("deck"))["equal"]
    np.testing.assert_allclose(revised.audio(), b.audio() * gain, rtol=2e-7)
    assert np.isclose(np.max(abs(revised.audio())), 10 ** (-2.5 / 20))
    # Test actual state restoration without overriding the saved parameter.
    (PROJECTS / "mix.state").write_bytes(revised.state("mix"))
    del c["nodes"]["mix"]["params"]
    c["nodes"]["mix"]["files"] = {"state": "mix.state"}
    ep.save(c, PROJECTS / "recall.json")
    recall = ep.render(PROJECTS / "recall.json", store=STORE, fresh=True)
    assert audio.compare(recall.audio(), revised.audio())["equal"]

    runs = {"a": a, "b": b, "c": revised, "recall": recall}
    for label, run in runs.items():
        print(label, audio.analyze(run.audio(), RATE))
        if label != "recall":
            run.export(OUT / f"{label}.wav")
            run.export(OUT / f"{label}-tines.wav", "tines")
    (OUT / "runs.json").write_text(json.dumps({k: str(r.path) for k, r in runs.items()}))
    sys.stdout.flush()
    subprocess.run([sys.executable, __file__, "verify"], check=True, creationflags=BACKGROUND)


if __name__ == "__main__":
    if sys.argv[1:] == ["verify"]:
        verify()
    elif not sys.argv[1:]:
        compose()
    else:
        raise SystemExit("usage: study.py [verify]")
