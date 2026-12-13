"""Program an audio graph as data. See endpin.describe() for the public interface."""

import inspect
import json
import os
import re
import shutil
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from ._planning import retention
from .incremental import Audition, Preview, plan, preview
from .isolation import WorkerError, call
from .project import atomic_write, canonical, dependencies, digest, load, save, sha, validate
from .transport import Session, devices, perform, play, record, rehearse

__all__ = ["render", "batch", "plan", "preview", "Preview", "Audition",
           "open_run", "probe", "scan", "validate", "save", "load",
           "describe", "Render", "WorkerError", "Session", "devices", "perform", "play", "record", "rehearse"]


class Render:
    """A committed render. manifest contains stats, hashes, provenance and timings."""

    def __init__(self, path):
        self.path = Path(path).resolve()
        self.manifest = json.loads(self.path.read_bytes())
        self.store = self.path.parent.parent
        for key in [self.manifest["snapshot"], *(n["key"] for n in self.manifest["nodes"].values())]:
            if not re.fullmatch("[0-9a-f]{64}", key):
                raise ValueError("invalid object identifier")
        self.project = self.store / "projects" / self.manifest["snapshot"] / "project.json"

    def _object(self, node):
        name = node if node is not None else self.manifest["targets"][0]
        info = self.manifest["nodes"][name]
        if not info.get("retained", True):
            raise KeyError(f"signal was not retained: {name}")
        return self.store / "objects" / info["key"]

    def audition(self):
        """Verify a baseline once for repeated previews against its immutable inputs."""
        return Audition(self)

    def audio(self, node=None):
        """Read-only mmap of a rendered node or first target, float32 [channels, frames]."""
        import numpy as np
        return np.load(self._object(node) / "audio.npy", mmap_mode="r", allow_pickle=False)

    def state(self, node):
        """Opaque plugin state captured after processing, or None when unavailable."""
        path = self._object(node) / "state.bin"
        return path.read_bytes() if path.is_file() else None

    def checkpoint(self, node, frame):
        """Read verified Python processor state immediately before a saved block boundary."""
        from . import _checkpoints
        if type(frame) is not int:
            raise ValueError("checkpoint frame must be an integer")
        return _checkpoints.restore(self._object(node), self.manifest["nodes"][node], frame)

    def verify(self):
        """Hash all snapshot inputs and all retained buffers and states against the manifest."""
        from . import _checkpoints, _planning
        m = self.manifest
        project = load(self.project)
        files = {f for node in project["nodes"].values() for f in dependencies(node)}
        if files != set(m["files"]) or digest([project, m["files"]]) != m["snapshot"]:
            raise ValueError("snapshot project changed")
        order = validate(project, m["targets"])
        if (any(m[f] != project[f] for f in ("rate", "frames", "output")) or
                set(order) != set(m["nodes"])):
            raise ValueError("run layout differs from snapshot")
        for filename, expected in m["files"].items():
            if sha(self.project.parent / filename) != expected:
                raise ValueError(f"snapshot input changed: {filename}")
        policy = retention(m.get("retain", "all"))
        recipes = _planning.recipes(project, order, m["files"], m["environment"])
        for node, info in m["nodes"].items():
            kept = policy == "all" or (policy == "targets" and node in m["targets"])
            if info.get("retained", True) is not kept:
                raise ValueError(f"invalid retention: {node}")
            if not kept:
                continue
            base = self._object(node)
            meta = json.loads((base / "meta.json").read_bytes())
            if any(info.get(k) != meta.get(k) for k in ("sha256", "state_sha256", "stats",
                                                        "checkpoints", "recipe")):
                raise ValueError(f"object metadata changed: {node}")
            _checkpoints.check_contract(meta, project["nodes"][node], m["frames"], recipes[node])
            _checkpoints.verify(base, meta)
            if sha(base / "audio.npy") != info["sha256"]:
                raise ValueError(f"buffer changed: {node}")
            if ("state_sha256" in info) != (base / "state.bin").is_file():
                raise ValueError(f"unexpected or missing state: {node}")
            if "state_sha256" in info and sha(base / "state.bin") != info["state_sha256"]:
                raise ValueError(f"state changed: {node}")
        return True

    def checkout(self, directory):
        """Copy editable declared inputs and project into a new directory. Returns JSON path."""
        self.verify()
        directory = Path(directory)
        directory.mkdir(parents=True, exist_ok=False)
        for filename in ["project.json", *self.manifest["files"]]:
            dst = directory / filename
            dst.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(self.project.parent / filename, dst)
        return directory / "project.json"

    def export(self, path, node=None, *, pcm16=False):
        """Write the named signal or first target to an atomic WAV file."""
        from .audio import write
        return write(path, self.audio(node), self.manifest["rate"], pcm16=pcm16)


def open_run(path):
    """Reopen a run from the manifest path without executing code."""
    return Render(path)


def render(project, *, root=None, store=".endpin", targets=None, fresh=False, retain="all",
           timeout=120, memory_mb=2048):
    """Execute a JSON path or dict in a new process. Dict files resolve from root or cwd."""
    start = time.perf_counter()
    if not isinstance(project, dict):
        if root is None:
            root = Path(project).resolve().parent
        project = load(project)
    validate(project, targets)
    store = Path(store).resolve()
    request = dict(action="render", project=project, root=str(Path(root or ".").resolve()),
                   store=str(store), targets=targets, fresh=fresh, retain=retention(retain))
    manifest = call(request, timeout, memory_mb)
    manifest["wall_seconds"] = time.perf_counter()-start
    path = store / "runs" / (uuid.uuid4().hex + ".json")
    atomic_write(path, canonical(manifest))
    return Render(path)


def batch(projects, *, jobs=2, **options):
    """Render independently in parallel, returning runs in input order. Limits are per job."""
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        return list(pool.map(lambda p: render(p, **options), projects))


def probe(path, index=0, *, timeout=15, memory_mb=1024):
    """Load one native module in a separate worker and return parameter metadata."""
    path = Path(path).resolve(strict=True)
    if not path.is_file() or type(index) is not int or index < 0:
        raise ValueError("provide a binary file and a nonnegative plugin index")
    return call(dict(action="probe", path=str(path), index=index), timeout, memory_mb)


def scan(*directories):
    """List candidate module files without loading them. Defaults to common desktop paths."""
    if not directories:
        if os.name == "nt":
            bases = [Path(os.environ.get("COMMONPROGRAMFILES", "C:/Program Files/Common Files")),
                     Path.home() / "AppData/Local/Programs/Common"]
            directories = [base / fmt for base in bases for fmt in ("VST3", "CLAP")]
        elif sys.platform == "darwin":
            directories = [p / "Library/Audio/Plug-Ins" / fmt for p in (Path("/"), Path.home())
                           for fmt in ("VST3", "CLAP")]
        else:
            directories = [Path.home()/".clap", Path.home()/".vst3"] + [
                Path(base) / fmt for base in ("/usr/lib", "/usr/local/lib") for fmt in ("clap", "vst3")]
    return sorted({str(p.resolve()) for d in directories for p in Path(d).rglob("*")
                   if p.is_file() and p.suffix.lower() in (".vst3", ".clap")})


def describe():
    """Return machine-readable project schema, callable signatures and capabilities."""
    from . import _mix, audio, midi, network, transport, vst3
    from .engine import Context
    api = [render, batch, plan, preview, open_run, probe, scan, validate, save, load,
           Render.audition, Audition.preview, Preview.audio, Preview.export,
           Render.audio, Render.export, Render.state, Render.checkpoint, Render.checkout, Render.verify, Context.curve,
           Context.module, network.Node, network.run,
           audio.info, audio.read, audio.write, audio.compare, audio.analyze, midi.read, midi.write,
           devices, perform, play, record, rehearse, Session.running, Session.stop, Session.wait,
           Session.status, Session.set, Session.replace, Session.read_tap]
    return dict(schema=json.loads(Path(__file__).with_name("project.schema.json").read_bytes()),
                example={"version":1, "rate":48000, "frames":48000, "output":"osc",
                         "nodes":{"osc":{"op":"python", "source":"waveform.py"}}},
                example_files={"waveform.py": "import numpy as np\ndef process(c):\n"
                               "    return .1*np.sin(2*np.pi*220*np.arange(c.frames)/c.rate)\n"},
                api={f"{f.__module__}.{f.__qualname__}": dict(signature=str(inspect.signature(f)),
                     help=inspect.getdoc(f)) for f in api}, timing="integer sample frames",
                processing="Live and Batch share Rust signal graphs. General project DAGs run in Batch.",
                live=dict(schema="#/schema/$defs/graph", batch_node="#/schema/$defs/patch",
                          example={"nodes":{"hz":{"op":"control","value":220},
                                            "wave":{"op":"sine","hz":"hz"},
                                            "level":{"op":"control","value":0.05},
                                            "out":{"op":"mul","a":"wave","b":"level"}},
                                   "outputs":["out"]},
                          test="python examples/live_patch.py uses synthetic audio without device access",
                          hardware="perform and play use output. record uses input plus output with graph.",
                          ports="raw input and backing channels, zero based. One output can broadcast in Live.",
                          timing="set and replace use absolute output frames in nondecreasing order",
                          controls="wait=False returns a Session. Queue acknowledgments precede application.",
                          ramps="0 steps immediately. N starts with 1/N and reaches target on sample N.",
                          taps="declare up to 16 node names before startup. read_tap reads up to 65536 frames.",
                          limits="16 MiB per message, 1024 nodes, 256 outputs, 1000000 events, 4194304 delay samples, 256 queued edits",
                          replacement="one at a time, new DSP state, absolute control timeline, active graph taps",
                          scope="Live executes Rust graph operators. Python processors and plugins run in Batch."),
                execution=dict(modes={"Live":"device clock", "Batch":"compute at available speed"},
                               plan="plan(project, base=run) estimates full work. Add start and stop for preview.",
                               actions=["skip", "read", "compute", "full"],
                               preview="preview(project, start=0, stop=4800) returns ephemeral targets",
                               audition="run.audition().preview(edited_dict, start=0, stop=4800) pins files",
                               capabilities="Python opts into range=true or a fixed block size in frames",
                               block=dict(block="positive integer frames, last block may be shorter",
                                          returns="(audio, state_bytes), initially b''",
                                          checkpoint_every="optional positive block count between saved states",
                                          lookahead="future input frames only, clipped at project end",
                                          resume="pass base=run to preview or preview --base RUN.json",
                                          event_causal="range processors can promise events cannot affect earlier output"),
                               fallback="Python defaults, uncached patches and plugins require the whole timeline",
                               retain=dict(all="render default, all signals", targets="requested signals only",
                                           metrics="statistics only, no new persistent signal or plugin state")),
                transport=dict(**_mix.describe(), binary_present=transport.BINARY.is_file(),
                               build="cargo build --manifest-path core/Cargo.toml --release --locked",
                               commands=["devices", "record", "play", "perform", "rehearse"],
                               device_access="record opens input, play and perform open output. A graph, backing or monitoring adds output to record.",
                               offline="rehearse takes WAV input and never opens hardware",
                               timing="record uses a finite frame limit; wait=False returns a Session",
                               capture="dry float32 WAV, new path only, plus <take>.json",
                               gaps="missing dry frame intervals [start, end), zero-filled",
                               alignment="independent input/output clocks, no automatic latency compensation"),
                buffer="float32 [channels,frames]",
                context=dict(name="node ID", rate="sample rate, Hz", frames="stop - start",
                             start="absolute first frame", stop="exclusive end", project_frames="timeline length",
                             inputs="port to read-only float32 array [channels, frames]",
                             events="sorted with stable ties, block processors see only [start, stop)",
                             state="block processors receive previous state bytes or b'' initially",
                             future="block processors get read-only lookahead arrays per input",
                             memo="block-local job cache for rebuildable constants only, empty after restore",
                             rng="numpy.random.Generator derived from seed and node ID",
                             params="constant JSON values", automation="raw curves by name",
                             curve="curve(name, default=0) -> float64 per frame",
                             files="declared name to snapshot pathlib.Path",
                             module="module(alias) loads a declared Python helper"),
                run=dict(path="manifest JSON", project="snapshot JSON",
                         manifest="run metadata, nodes keyed by ID include stats, seconds, cached, key, sha256",
                         audio="audio(node=None) maps a named output or first target",
                         state="state(node) returns captured bytes or None",
                         checkpoint="checkpoint(node, frame) reads verified state before a saved frame",
                         default_store=".endpin", error="WorkerError or CLI exit 1 with JSON stderr"),
                plugins={"CLAP": "effects, plain step changes",
                         "vst3_build_present": vst3.available(),
                         "VST3": "optional Windows x64 build, matching single buses, normalized steps"},
                security="trusted code only, process limits are not a security sandbox")
