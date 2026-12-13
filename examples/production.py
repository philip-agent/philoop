"""Run a synthetic tracking session, then reconsider the comp without recording again."""
from copy import deepcopy
from pathlib import Path
from shutil import copyfile
from tempfile import mkdtemp

import numpy as np

import airlathe as al
import endpin as ep
from airlathe import audio


def produce(root):
    rate = 48000
    # Render the accompaniment once. A visit can begin inside a stateful effect.
    t = np.arange(rate * 2) / rate
    audio.write(root / "pulse.wav", .1 * np.sin(2*np.pi*110*t) * np.exp(-9*(t % .5)), rate)
    song = dict(version=1, rate=rate, frames=len(t), output="band",
                nodes={"band": dict(op="sample", files={"audio": "pulse.wav"})})
    score = dict(tempo=[[0, 120]], regions={"answer": [{"beat": 2}, {"beat": 4}]})
    base = ep.arrange(song, score)
    band = al.render(base, root=root)
    order = ep.route(base, ["answer"] * 3)
    band.export(root / "backing.wav")

    # Three performances. The synthetic guide mimics a separate loopback channel.
    # Both channels experience the same 73-frame delay. Leave room for post-roll.
    phrase = .12 * np.sin(2*np.pi*330*t[:rate]) * np.sin(np.pi*t[:rate])**2
    passes = np.concatenate([phrase * .7, phrase, phrase * 1.4])
    guide = np.random.default_rng(7).normal(0, .05, len(passes))
    source = np.pad(np.stack([passes, guide]), ((0, 0), (73, 0)))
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
    performance = al.performance_project(report, source="dry.wav", backing="backing.wav")
    replay = al.render(al.save(performance, root / "performance.json"), fresh=True)
    assert audio.compare(replay.audio(), audio.read(root / "heard.wav")[1])["equal"]

    # Keep the raw take and guide for re-analysis. Only channel zero enters the song.
    dry, loopback = audio.read(root / "dry.wav")[1]
    audio.write(root / "voice.wav", dry, rate)
    audio.write(root / "guide.wav", guide, rate)
    calibration = dict(windows=[[0, 512], [48000, 48512], [139000, 139512]], max_lag=256)
    fit = ep.calibrate(audio.read(root / "guide.wav")[1][0], loopback, **calibration)
    score["takes"] = {"voice": "voice.wav"}
    region = ep.span(song, score, "answer")
    choices = [ep.punch(report, "voice", region, visit=i, alignment=fit) for i in range(3)]

    # This producer wants a particular RMS. Change the criterion or listen to
    # all three. No selection rule is part of the project or transport contract.
    rms = [audio.analyze(dry[c["offset"]:c["offset"] + rate], rate)["rms"] for c in choices]
    base["metadata"]["session"] = dict(calibration=calibration, alignment=fit, choices=choices, rms=rms)
    # Preserve the evidence and selection code independently of today's mix.
    copyfile(__file__, root / "production.py")
    base["attachments"] = dict(producer="production.py", report="dry.wav.json",
                               original="dry.wav", guide="guide.wav", backing="backing.wav",
                               monitor="color.py", project="performance.json", heard="heard.wav")

    def select(target):
        i = min(range(len(choices)), key=lambda j: abs(rms[j] - target))
        edit = deepcopy(score)
        edit["clips"] = {"answer": choices[i]}
        project = ep.arrange(base, edit)
        project["metadata"]["selection"] = dict(target_rms=target, visit=i)
        return project

    first = al.render(al.save(select(.05), root / "first.json"), base=band)
    second = al.save(select(.075), root / "second.json")
    excerpt = al.preview(second, start=region[0], stop=region[1], base=first)
    final = al.render(second, base=first)
    assert audio.compare(excerpt.audio(), final.audio(start=region[0]))["equal"]
    assert not audio.compare(first.audio(), final.audio())["equal"]
    recovered = final.checkout(root / "recovered").parent
    session = al.load(recovered / "project.json")["metadata"]["session"]
    assert ep.calibrate(audio.read(recovered / "guide.wav")[1][0], audio.read(recovered / "dry.wav")[1][1],
                        **session["calibration"]) == session["alignment"]
    monitor = al.render(recovered / "performance.json", fresh=True)
    assert audio.compare(monitor.audio(), audio.read(recovered / "heard.wav")[1])["equal"]
    final.export(root / "second.wav")
    print(root, rms, final.path)


if __name__ == "__main__":
    parent = Path("artifacts/production")
    parent.mkdir(parents=True, exist_ok=True)
    produce(Path(mkdtemp(dir=parent)))
