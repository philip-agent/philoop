"""Run `python examples/reconsider.py PATH/first.json NEW_DIRECTORY` on a trusted example."""
import json
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

import airlathe as al
import endpin as ep
from airlathe import audio


def choose(first):
    """Try a timing criterion without importing or running the previous producer."""
    root = first.path.parent
    project, score = first.project, first.score
    rows = project["metadata"]["session"]["passes"]
    region = first.decision["region"]
    start, stop = ep.span(project, score, region)
    take = score["clips"][region]["take"]
    dry = audio.read(root / score["takes"][take])[1][0]
    backing = audio.read(root / project["attachments"]["backing"])[1][0]

    # The second pulse starts halfway through this two-beat phrase. Compare
    # the strongest samples in project frames, using the applied clock map.
    beat = (start + stop) // 2
    accent = beat + int(np.argmax(np.abs(backing[beat:stop])))
    available = {row["id"]: row for row in rows if row["clip"] is not None}
    peaks = {}
    for key, row in available.items():
        lo, hi = row["capture"]
        peak = int(np.argmax(np.abs(dry[lo:hi])))
        peaks[key] = start + peak / row["clip"]["speed"]
    chosen = min(peaks, key=lambda key: abs(peaks[key] - accent))
    score["clips"][region] = available[chosen]["clip"]
    decision = dict(intent="Land the swell on the second pulse", program="reconsider.py",
                    region=region, pass_id=chosen, accent_frame=accent, peak_frames=peaks)
    with (root / "reconsider.py").open("xb") as dest:
        dest.write(Path(__file__).read_bytes())
    project["attachments"]["second_producer"] = "reconsider.py"
    return first.branch(root / "second.json", project=ep.arrange(project, score), decision=decision)


def audition(root):
    first, second = ep.open_session(root)
    store = root / ".airlathe"
    region = first.decision["region"]
    versions = {"first": first, "second": second}
    previews = {name: rev.preview(region, store=store) for name, rev in versions.items()}
    comparison = ep.compare_phrases(previews, match=True)
    report = comparison["report"]
    report["revisions"] = {name: rev.id for name, rev in versions.items()}
    (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    for name, samples in comparison["audio"].items():
        audio.write(root / f"{name}-answer.wav", samples, report["rate"])

    # Check the original audition and both raw previews before listening at
    # matched levels. The fresh renders use only the exported v1 graphs.
    original = audio.read(root / "first-audition.wav")[1]
    np.testing.assert_array_equal(previews["first"].audio(), original)
    assert not report["versions"]["second"]["difference"]["equal"]

    def reproduce(name):
        run = al.render(versions[name].path, fresh=True, store=store)
        run.verify()
        np.testing.assert_array_equal(previews[name].audio(),
                                      run.audio(start=report["start"], stop=report["stop"]))
        return run

    reproduce("first")
    final = reproduce("second")
    final.export(root / "second.wav")

    # Recover a snapshot with the supporting files, then check capture timing
    # and the observed monitor separately from either musical choice.
    snapshot = ep.open_revision(final.checkout(root / "recovered"), expected=second.id)
    recovered = snapshot.path.parent
    session = snapshot.project["metadata"]["session"]
    guide = audio.read(recovered / "guide.wav")[1][0]
    loopback = audio.read(recovered / "dry.wav")[1][1]
    assert ep.calibrate(guide, loopback, **session["calibration"]) == session["alignment"]
    monitor = al.render(recovered / "performance.json", fresh=True, store=store)
    np.testing.assert_array_equal(monitor.audio(), audio.read(recovered / "heard.wav")[1])
    rms = first.decision["rms"]
    print(root, [rms[row["id"]] for row in session["passes"] if row["id"] in rms], final.path)


def reconsider(path, destination):
    # Stage just the original choice, so this works even if the source already
    # contains other branches. Never modify the previous producer's directory.
    with TemporaryDirectory() as scratch:
        work = Path(scratch) / "work"
        ep.export_session([ep.open_revision(path)], work)
        first, = ep.open_session(work)
        ep.export_session([first, choose(first)], destination)
    audition(destination)


if __name__ == "__main__":
    reconsider(Path(sys.argv[1]), Path(sys.argv[2]))
