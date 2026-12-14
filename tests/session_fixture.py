"""Temporary, device-free inputs for the Rust desktop regression suite."""

import importlib.util
import os
import sqlite3
import sys
import time
from pathlib import Path

import endpin as ep
import numpy as np
import soundfile as sf

from roomful import starter


def legacy_writer():
    """Load a separate, trusted Endpin checkout for historical writer tests."""
    init = Path(os.environ["ROOMFUL_LEGACY_ENDPIN"]) / "endpin" / "__init__.py"
    spec = importlib.util.spec_from_file_location("legacy_endpin", init)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def layout(path, action):
    """Follow an external writer through a channel error and its repair."""
    root = path.parent
    stereo = dict(track="one", take="stereo", span=[0, 512])
    gain = dict(path=["tracks", "one", "gain"], value=.3)
    remove = dict(path=["clips", "stereo"])
    if action in ("layout", "layout-valid", "layout-broken"):
        sf.write(root / "mono.wav", np.full(512, .25), 48000, subtype="FLOAT")
        sf.write(root / "stereo.wav", np.tile([.5, .75], (512, 1)), 48000, subtype="FLOAT")
        song = ep.new_song(frames=512)
        score = song["metadata"]["arrangement"]["score"]
        nodes = {str(i): dict(op="input", channel=i) for i in range(2)}
        score.update(
            tracks=dict(one=dict(effects=["swap"]), two={}),
            effects=dict(swap=dict(op="patch", graph=dict(nodes=nodes, outputs=["1", "0"]))),
            takes=dict(mono="mono.wav", stereo="stereo.wav"),
            clips=dict(mono=dict(track="one", take="mono", span=[0, 512]), stereo=stereo),
        )
        revision = ep.save_revision(ep.arrange(song, score), root / "original.json")
        if action == "layout":
            ep.create_workspace(revision, path, schema=1, retain_inputs=False)
        else:
            old = legacy_writer().create_workspace(revision.path, path)
            old.edit([dict(gain, value=1)], expected=old.current_token(), actor="legacy")
            if action == "layout-broken":
                old.edit([remove], expected=old.current_token(), actor="legacy")
    elif action == "layout-reset":
        ws = ep.Workspace(path)
        ws.edit([gain, dict(path=["tracks", "one", "name"], value="Swapped"),
                 dict(path=["clips", "mono", "span"], value=[0, 256]),
                 dict(path=["regions"], value={"intro": [0, 256]}),
                 dict(path=["tracks", "two"]), dict(path=["tracks", "three"], value={})],
                expected=ws.current_token(), actor="arranger")
    else:
        assert action in ("layout-gain", "layout-break", "layout-pair", "layout-repair")
        if action != "layout-repair":
            old = legacy_writer().Workspace(path)
            old.edit([gain, remove] if action == "layout-break" else [gain],
                     expected=old.current_token(), actor="legacy")
        if action in ("layout-repair", "layout-pair"):
            ws = ep.Workspace(path)
            ws.edit([dict(path=["clips", "stereo"], value=stereo)],
                    expected=ws.current_token(), actor="arranger")
    # The desktop must never change this v1 file during observation or Play.
    ep.Workspace(path).snapshot(verify=True)
    (root / "before.bin").write_bytes(path.read_bytes())


def edit(path, track, field, value):
    ws = ep.Workspace(path)
    ws.edit([dict(path=["tracks", track, field], value=float(value))],
            expected=ws.current_token(), actor="another musician")


def fixture(path, mode):
    root = path.parent
    if mode == "demo":
        project = starter.create(root / "stock")
    elif mode in ("starter-dry", "starter-insert", "starter-events"):
        # Identical processor declarations on two buses. Only the instrument
        # receives score notes. The insert gets an unmistakable dry signal.
        base = ep.new_song(frames=16384)
        score = base["metadata"]["arrangement"]["score"]
        (root / "stock.py").write_bytes(Path(starter.__file__).with_name("voices.py").read_bytes())
        keys = dict(op="python", source="stock.py", params=dict(voice="Keys", delay=137))
        sf.write(root / "dry.wav", np.full(16384, .375), 48000, subtype="FLOAT")
        score.update(
            tracks=dict(backing=dict(pan=-1), melody=dict(pan=1, instruments=["keys"])),
            instruments=dict(keys=keys),
            notes=dict(hit=dict(instrument="keys", pitch=69, velocity=100, span=[32, 1024])),
            takes=dict(dry="dry.wav"),
            clips=dict(dry=dict(take="dry", span=[0, 16384])),
        )
        if mode != "starter-dry":
            score["tracks"]["backing"]["effects"] = ["insert"]
            score["effects"]["insert"] = dict(keys)
            if mode == "starter-events":
                score["effects"]["insert"]["events"] = [
                    dict(frame=0, midi=[144, 60, 100], note_id="voice"),
                    dict(frame=512, midi=[128, 60, 0], note_id="voice"),
                ]
        project = ep.arrange(base, score)
    elif mode == "wide":
        # Valid offline. A patch selects two channels before the stereo stem.
        sf.write(root / "wide.wav", np.tile([.125, .25, .5], (128, 1)), 48000, subtype="FLOAT")
        base = ep.new_song(frames=128)
        score = base["metadata"]["arrangement"]["score"]
        nodes = {str(i): dict(op="input", channel=i) for i in range(2)}
        score["tracks"]["kit"] = dict(effects=["select"])
        score["effects"]["select"] = dict(op="patch", graph=dict(nodes=nodes, outputs=["0", "1"]))
        score["takes"]["wide"] = "wide.wav"
        score["clips"]["Bass Breakdown"] = dict(track="kit", take="wide", span=[0, 128], speed=.5)
        project = ep.arrange(base, score)
    elif mode == "varispeed":
        # Eight samples per cycle at 24 kHz. Offset the first peak from frame zero.
        wave = np.resize([0., .25, .5, .25, 0., -.25, -.5, -.25], 6005)
        sf.write(root / "bass.wav", wave, 24000, subtype="FLOAT")
        base = ep.new_song(frames=96000)
        score = base["metadata"]["arrangement"]["score"]
        score["takes"]["bass"] = "bass.wav"
        score["clips"]["Bass Breakdown"] = dict(
            take="bass", span=[0, 24000], speed=.5, offset=5, gain=.5, fade_in=32, fade_out=32)
        project = ep.arrange(base, score)
    else:
        count = int(mode) if mode.isnumeric() else 0
        frames = 96000 + count * 4800
        base = ep.new_song(frames=frames)
        source = root / "sound.py"
        source.write_bytes(Path(starter.__file__).with_name("voices.py").read_bytes())
        if mode == "offline":
            source.write_text("def process(c):\n"
                              "    import numpy as np\n"
                              "    return np.full((2, c.frames), c.params['depth'])\n")
        # Distinguishable source offsets. The right channel is independent.
        sf.write(root / "left.wav", .25 + np.arange(24000) / 96000, 48000, subtype="FLOAT")
        sf.write(root / "right.wav", ((np.arange(96000) % 256) + 1) / 1024, 48000, subtype="FLOAT")
        score = base["metadata"]["arrangement"]["score"]
        score.update(
            tempo=[[0, 120]],
            tracks={"backing": dict(name="Tape", gain=1, pan=-1),
                    "right": dict(name="Reference", pan=1),
                    "keys": dict(name="Keys", pan=-1, instruments=["p"])},
            takes={"a": "left.wav", "b": "right.wav"},
            clips={"moving": dict(take="a", span=[0, 24000]),
                   "guide": dict(take="b", track="right", span=[0, 96000])},
            instruments={"p": dict(op="python", source=source.name,
                                   params=dict(voice="Pluck", delay=4800, depth=.05))},
            notes={"hit": dict(instrument="p", pitch=60, velocity=95,
                               span=[{"beat": 1}, {"beat": 1.25}])},
            regions={"head": [0, 4096], "turn": [4096, 8192], "all": [0, 96000]},
        )
        if mode == "implicit":
            del score["tracks"]["backing"]
        if mode == "double":
            sf.write(root / "double.wav", np.full(12000, .125), 48000, subtype="DOUBLE")
        for i in range(count):
            onset = 96000 + i * 4800
            score["notes"][f"other{i}"] = dict(instrument="p", pitch=48+i % 24, velocity=85,
                                                span=[onset, onset + 2400])
        project = ep.arrange(base, score)
    revision = ep.save_revision(project, root / "original.json")
    if mode.startswith("legacy"):
        # A real v1 copy with a previously used file in redo history only.
        ws = ep.create_workspace(revision, path, shared=True, schema=1, retain_inputs=False)
        old = root / "retired.wav"
        sf.write(old, np.full(128, .2), 48000, subtype="FLOAT")
        changed = ws.edit([
            dict(path=["takes", "old"], value=old.name),
            dict(path=["clips", "former"], value=dict(take="old", span=[0, 128])),
        ], expected=ws.current_token(), actor="former editor")
        ws.undo(expected=changed["token"], actor="former editor")
        if mode == "legacy-missing":
            old.unlink()
        (root / "before.bin").write_bytes(path.read_bytes())
    else:
        ep.create_workspace(revision, path, shared=True, schema=2)
    if mode in ("demo", "basic", "varispeed", "wide") or mode.startswith("starter-"):
        data = ep.preview(project, start=0, stop=project["frames"], root=root, store=root / "reference").audio()
        np.asarray(data.T, dtype="<f4").tofile(root / "reference.f32")


if __name__ == "__main__":
    workspace = Path(sys.argv[1])
    action = sys.argv[2]
    if action.startswith("layout"):
        layout(workspace, action)
    elif action == "peer":
        edit(workspace, *sys.argv[3:])
        print("saved", flush=True)
    elif action == "verify-double":
        snapshot = ep.Workspace(workspace).snapshot(verify=True)
        source = next(name for name in snapshot["score"]["takes"].values()
                      if name.startswith("roomful-"))
        root = workspace.parent
        assert (root / source).read_bytes() == (root / "double.wav").read_bytes()
        assert sf.info(root / source).subtype == "DOUBLE"
        audio, rate = sf.read(root / "bounce.wav")
        assert rate == 48000 and len(audio) == 128
        np.testing.assert_allclose(audio[:, 0], .375 + np.arange(128) / 96000, atol=2e-6)
    elif action == "verify-take":
        name, expected, sequence = sys.argv[3:]
        snapshot = ep.Workspace(workspace.with_name(name)).snapshot(verify=True)
        assert snapshot["token"].endswith("." + sequence), snapshot["token"]
        gain = snapshot["score"]["tracks"]["backing"]["gain"]
        assert abs(gain - float(expected)) < 1e-6, gain
    elif action == "verify-release":
        snapshot = ep.Workspace(workspace).snapshot(verify=True)
        assert snapshot["token"].endswith(".1"), snapshot["token"]
        gain = snapshot["score"]["tracks"]["backing"]["gain"]
        assert abs(gain - .32) < 1e-6, gain
    elif action == "recover":
        ws = ep.Workspace(workspace)
        version = ws.export_v1(workspace.parent / "fork.sqlite", expected=ws.current_token(),
                               before_upgrade=True)
        assert version.snapshot()["can_redo"]
        assert version.snapshot()["score"]["tracks"]["backing"]["gain"] == 1
        for name in ("left.wav", "right.wav", "sound.py", "retired.wav"):
            restored = workspace.parent / ("restored-" + name)
            ep.recover_input(workspace, name, restored)
            assert restored.read_bytes() == (workspace.parent / name).read_bytes()
    elif action == "lock":
        with sqlite3.connect(workspace) as db:
            db.execute("BEGIN IMMEDIATE")
            print("locked", flush=True)
            time.sleep(2)
            db.rollback()
    else:
        fixture(workspace, action)
