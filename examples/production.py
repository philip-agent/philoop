"""Should the answer hit a target level or swell on the beat? A file-only handoff."""
import subprocess
import sys
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory
from uuid import uuid4

import numpy as np

import airlathe as al
import endpin as ep
from airlathe import audio


def track(root):
    rate = 48000
    store = root / ".airlathe"
    # Render the accompaniment once. A visit can begin inside a stateful effect.
    t = np.arange(rate * 2) / rate
    audio.write(root / "pulse.wav", .1 * np.sin(2*np.pi*110*t) * np.exp(-9*(t % .5)), rate)
    song = dict(version=1, rate=rate, frames=len(t), output="band",
                nodes={"band": dict(op="sample", files={"audio": "pulse.wav"})})
    score = dict(tempo=[[0, 120]], regions={"answer": [{"beat": 2}, {"beat": 4}]})
    base = ep.arrange(song, score)
    band = al.render(base, root=root, store=store)
    visits = ["answer"] * 3
    order = ep.route(base, visits)
    band.export(root / "backing.wav")

    # Three performances. The synthetic guide mimics a separate loopback channel.
    # Both channels experience the same 73-frame delay. Leave room for post-roll.
    def phrase(level, peak):
        phase = np.interp(t[:rate], [0, peak, 1], [0, .5, 1])
        return level * np.sin(2*np.pi*330*t[:rate]) * np.sin(np.pi*phase)**2

    voice = np.concatenate([phrase(.084, .42), phrase(.12, .58), phrase(.168, .5)])
    guide = np.random.default_rng(7).normal(0, .05, len(voice))
    source = np.pad(np.stack([voice, guide]), ((0, 0), (73, 0)))
    audio.write(root / "source.wav", source, rate)
    (root / "color.py").write_text(
        "import numpy as np\ndef process(c):\n    return np.tanh(2*c.inputs['audio']), b''\n",
        encoding="utf8")
    graph = dict(nodes={"v": dict(op="input", channel=0), "b": dict(op="backing", channel=0),
                        "mix": dict(op="add", a="v", b="b")}, outputs=["mix"])
    report = al.rehearse(root / "source.wav", root / "dry.wav", root=root,
                         effects=[dict(op="python", source="color.py", capabilities={"block": 512})],
                         backing=root / "backing.wav", route=order, graph=graph,
                         monitor_file=root / "heard.wav", output_channels=1)
    assert not report["gaps"] and report["complete"]
    assert not report["monitor_gaps"] and report["effects"]["error"] is None
    performance = al.performance_project(report, source="dry.wav", backing="backing.wav")
    al.save(performance, root / "performance.json")

    # Keep the raw take and guide for re-analysis. Only channel zero enters the song.
    dry, loopback = audio.read(root / "dry.wav")[1]
    audio.write(root / "voice.wav", dry, rate)
    audio.write(root / "guide.wav", guide, rate)
    calibration = dict(windows=[[0, 512], [48000, 48512], [139000, 139512]], max_lag=256)
    fit = ep.calibrate(audio.read(root / "guide.wav")[1][0], loopback, **calibration)
    score["takes"] = {"voice": "voice.wav"}
    region = ep.span(song, score, "answer")
    rows = ep.passes(report, "voice", region, alignment=fit)
    base["metadata"]["session"] = dict(visits=visits, route=order, calibration=calibration,
                                       alignment=fit, passes=rows)

    # This producer wants a particular dry level. Keep the measurements by pass
    # alongside the decision, separate from the shared capture evidence.
    target = .05
    available = {row["id"]: row for row in rows if row["clip"] is not None}
    rms = {}
    for key, row in available.items():
        lo, hi = row["capture"]
        rms[key] = audio.analyze(dry[lo:hi], rate)["rms"]
    chosen = min(rms, key=lambda key: abs(rms[key] - target))
    score["clips"] = {"answer": available[chosen]["clip"]}
    decision = dict(intent="Keep the answer near the target dry RMS", program="production.py",
                    region="answer", pass_id=chosen, target_rms=target, rms=rms)
    project = ep.arrange(base, score)
    start, stop = region
    excerpt = al.preview(project, root=root, start=start, stop=stop, base=band, store=store)
    excerpt.export(root / "first-audition.wav")
    copyfile(__file__, root / "production.py")
    project["attachments"] = dict(producer="production.py", report="dry.wav.json",
                                  source="source.wav", original="dry.wav", guide="guide.wav",
                                  backing="backing.wav", monitor="color.py", project="performance.json",
                                  heard="heard.wav", audition="first-audition.wav")
    return ep.save_revision(project, root / "first.json", decision=decision)


def produce(root):
    # Remove the recording workspace and its Airlathe store before handoff.
    with TemporaryDirectory() as folder:
        handoff = Path(folder) / "handoff"
        with TemporaryDirectory() as scratch:
            ep.export_session([track(Path(scratch))], handoff)
        program = Path(__file__).resolve().with_name("reconsider.py")
        result = subprocess.run([sys.executable, program, "first.json", root.resolve()],
                                cwd=handoff, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        sys.stdout.buffer.write(result.stdout)
        sys.stderr.buffer.write(result.stderr)
        result.check_returncode()


if __name__ == "__main__":
    produce(Path("artifacts/production") / uuid4().hex)
