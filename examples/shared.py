"""Can a listener lower the band while another producer changes the melody? No devices."""
import json
import runpy
import shutil
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

import numpy as np

import airlathe as al
import endpin as ep
from airlathe import audio


def prepare(root):
    # Start with just the five-second answer from Night Crossing.
    source = Path(__file__).with_name("song.py")
    song = runpy.run_path(str(source))
    with TemporaryDirectory() as tmp:
        full, _ = song["compose"](Path(tmp))
        start, stop = ep.route(full.project, ["answer"])[0]
        rate, band = audio.read(Path(tmp) / "band.wav")
        audio.write(root / "band.wav", band[:, start:stop], rate)
        for name in ("fall.wav", "rise.wav"):
            shutil.copyfile(Path(tmp) / name, root / name)
    shutil.copyfile(source, root / "song.py")
    shutil.copyfile(__file__, root / "shared.py")
    frames = stop - start
    project = ep.new_song(frames=frames, rate=rate)
    project["attachments"] = {"composition": "song.py", "trial": "shared.py"}
    score = project["metadata"]["arrangement"]["score"]
    score["regions"]["answer"] = [0, frames]
    for name in ("band", "fall", "rise"):
        score["tracks"][name] = dict(mute=name == "rise")
        score["takes"][name] = name + ".wav"
        score["clips"][name] = dict(take=name, span="answer", track=name, gain=song["GAIN"])
    for name in ("fall", "rise"):
        score["clips"][name]["fade_out"] = song["frame"](.28)
    return ep.save_revision(ep.arrange(project, score), root / "original.json",
                            decision={"intent": "Compare two answers over the same band"})


def compare(root):
    original = prepare(root)
    # Both clients run as one user. For trusted editors with separate accounts,
    # pass shared=True to inherit the project folder's file permissions.
    human = ep.create_workspace(original, root / "song.sqlite")
    agent = ep.Workspace(human.path)
    initial = agent.snapshot()
    token = initial["token"]
    for gain in (.95, .85):
        view = human.edit([dict(path=["tracks", "band", "gain"], value=gain)],
                          actor="listener", expected=token, gesture="band-drag")
        token = view["token"]
    a = human.publish(root / "A.json", expected=token, decision={"intent": "Lower the band"})

    # The producer started before the drag. Check the intervening edits
    # explicitly before carrying its idea forward on the listener's mix.
    changes = [dict(path=["tracks", "fall", "mute"], value=True),
               dict(path=["tracks", "rise", "mute"], value=False)]
    try:
        agent.edit(changes, actor="producer", expected=initial["token"])
    except ep.Conflict:
        events = agent.changes(initial["token"])
        if any(change["path"] != ["tracks", "band", "gain"]
               for event in events for change in event["edits"]):
            raise
        alternate = agent.edit(changes, actor="producer", expected=events[-1]["token"])
    else:
        raise AssertionError("a stale proposal was accepted")
    b = agent.publish(root / "B.json", expected=alternate["token"],
                      decision={"intent": "Keep the new balance and try the rising melody"})
    assert a.diff(b)["tracks"] == ["fall", "rise"]
    a_again = human.undo(expected=alternate["token"], actor="listener")
    assert a_again["project"] == a.project

    # Play the same material twice, changing only the mixer on the second visit.
    store = root / ".airlathe"
    mix = ep.prepare_mix(a.project, root / "stems.wav", root=root, store=store)
    frames, rate = a.project["frames"], a.project["rate"]
    audio.write(root / "clock.wav", np.zeros(2 * frames), rate)
    heard = root / "comparison.wav"
    transport = ep.rehearse(root / "clock.wav", root / "dry.wav", backing=mix.path,
                            route=ep.route(a.project, ["answer", "answer"]), monitor_file=heard,
                            graph=mix.graph, paced=True, wait=False)
    try:
        latest = human.redo(expected=a_again["token"], actor="listener")
        assert latest["project"] == b.project
        request = mix.sync(transport, latest["project"], frame=frames, fade=128)
        report = transport.wait(timeout=30)
    finally:
        if transport.running():
            transport.stop(timeout=10)
    applied, = report["graph"]["patch"]["edits"]
    assert applied["frame"] == frames
    actual = audio.read(heard)[1]
    np.testing.assert_array_equal(actual[:, :frames], a.render(store=store, fresh=True).audio())
    fade = applied["fade"]
    after = b.render(store=store, fresh=True).audio()
    np.testing.assert_array_equal(actual[:, frames + fade:], after[:, fade:])

    # Verify the crossfade too, independently of Endpin and the editing database.
    replay = al.performance_project(report, source="dry.wav", backing="stems.wav")
    al.save(replay, root / "performance.json")
    np.testing.assert_array_equal(al.render(replay, root=root, store=store, fresh=True).audio(), actual)
    result = dict(requested_frame=frames, queued=request, applied_frame=applied["frame"],
                  fade=fade, revisions=[a.id, b.id], events=human.changes(initial["token"]))
    (root / "comparison.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    ep.export_session([original, a, b], root / "handoff")
    print(heard)


if __name__ == "__main__":
    destination = Path("artifacts/shared") / uuid4().hex
    destination.mkdir(parents=True)
    compare(destination)
