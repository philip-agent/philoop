"""Does the second kick sit better against the bass 20 ms later? No devices."""

import json
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory
from uuid import uuid4

import numpy as np

import endpin as ep
from airlathe import audio


RATE = 48000
FRAMES = 120000
BEFORE, AFTER = 4800, 9600
TARGETS = dict(mix="score/mix", kick="score/stem/kick", bass="score/stem/bass")


def compose(root):
    t = np.arange(FRAMES) / RATE
    audio.write(root / "bass.wav", .25 * np.sin(2 * np.pi * 55 * t), RATE)
    t = t[:2400]
    audio.write(root / "kick.wav", .5 * np.cos(2 * np.pi * 100 * t) * np.exp(-100 * t), RATE)
    copyfile(__file__, root / "hits.py")
    song = ep.new_song(frames=FRAMES, rate=RATE)
    song["attachments"] = dict(producer="hits.py")
    score = dict(tracks={"kick": {}, "bass": {}}, takes={"kick": "kick.wav", "bass": "bass.wav"},
                 clips={"pedal": dict(track="bass", take="bass", span=[0, FRAMES]),
                        "first": dict(track="kick", take="kick", span=[12000, 14400]),
                        "second": dict(track="kick", take="kick", span=[96000, 98400])})
    return ep.save_revision(ep.arrange(song, score), root / "original.json",
                            decision={"intent": "Hear both placements over a continuous bass"})


def onsets(project, score):
    # Two placements can use the same take. Keep the clip ID even if its order changes.
    return {key: ep.span(project, score, clip["span"])[0]
            for key, clip in score["clips"].items() if clip["track"] == "kick"}


def audition(original, store):
    root = original.path.parent
    second = original.score["clips"]["second"]["span"]
    edits = dict(original=[],
                 late=[dict(path=["clips", "second", "span"], value=[f + 960 for f in second])],
                 skip=[dict(path=["clips", "first"])])
    projects, starts, renders = {}, {}, {}
    options = dict(root=root, store=store, targets=list(TARGETS.values()), fresh=True)
    for name, changes in edits.items():
        score = ep.apply_edits(original.score, changes)
        projects[name] = ep.arrange(original.project, score)
        starts[name] = onsets(projects[name], score)
        renders[name] = ep.render(projects[name], **options)
        audio.write(root / f"{name}.wav", renders[name].audio(TARGETS["mix"]), RATE)

    def excerpt(name, anchor):
        start, stop = anchor - BEFORE, anchor + AFTER
        preview = ep.preview(projects[name], start=start, stop=stop, **options)
        files = {}
        for signal, target in TARGETS.items():
            samples = preview.audio(target)
            np.testing.assert_array_equal(samples, renders[name].audio(target, start=start, stop=stop))
            files[signal] = f"excerpts/{name}-{start}-{signal}.wav"
            audio.write(root / files[signal], samples, RATE)
        kick = np.abs(preview.audio(TARGETS["kick"])[0])
        peak = int(kick.argmax()) if kick.any() else None
        return preview, dict(frames=[start, stop], files=files, kick_peak=peak, difference={})

    (root / "excerpts").mkdir()
    hits = {}
    for key, anchor in starts["original"].items():
        # Fixed frames still have meaning when the hit is gone.
        previews, rows = {}, {}
        for name in projects:
            previews[name], rows[name] = excerpt(name, anchor)
        for signal, target in TARGETS.items():
            comparison = ep.compare_phrases(previews, target=target)
            for name, result in comparison["report"]["versions"].items():
                rows[name]["difference"][signal] = result["difference"]

        # Follow this placement in each score. Only moved hits need another preview.
        hits[key] = {}
        for name, fixed in rows.items():
            onset = starts[name].get(key)
            if onset is None:
                relative = None
            elif onset == anchor:
                relative = fixed
            else:
                moved, relative = excerpt(name, onset)
                for signal, target in TARGETS.items():
                    reference = previews["original"].audio(target)
                    relative["difference"][signal] = audio.compare(reference, moved.audio(target))
            hits[key][name] = dict(onset=onset, fixed=fixed, relative=relative)

    original.verify()
    return dict(revision=original.id, edits=edits, reference="original", rate=RATE,
                targets=TARGETS, hits=hits)


if __name__ == "__main__":
    destination = Path("artifacts/hits") / uuid4().hex
    destination.mkdir(parents=True)
    with TemporaryDirectory() as cache:
        report = audition(compose(destination), Path(cache))
    (destination / "comparison.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    print(destination)
