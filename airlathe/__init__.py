"""Program an audio graph as data. See airlathe.describe() for the public interface."""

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
from .monitor import monitor_project
from .performance import backing_slices, performance_project
from .incremental import Audition, Preview, PreviewBatch, _base_path, plan, preview
from .isolation import WorkerError, call
from .project import atomic_write, canonical, digest, load, save, sha, snapshot_files, validate
from .transport import Session, devices, perform, play, record, rehearse
from .storage import collect, guard, inventory
from .sandbox import _load_project, sandbox

__all__ = ["render", "batch", "plan", "preview", "Preview", "PreviewBatch", "Audition",
           "backing_slices",
           "performance_project", "monitor_project",
           "collect", "inventory", "inspect_project", "sandbox", "run",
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

    def audio(self, node=None, *, start=0, stop=None):
        """Read-only float32 [channels, frames]. Read only the chunks covering [start, stop)."""
        import numpy as np
        from . import _chunks, _planning
        name = node if node is not None else self.manifest["targets"][0]
        folder = self._object(name)
        info = self.manifest["nodes"][name]
        if stop is None:
            stop = self.manifest["frames"]
        _planning.window(self.manifest, start, stop)
        if "chunks" in info:
            meta = _planning.object_meta(folder)
            if any(meta.get(k) != info.get(k) for k in ("sha256", "chunks", "stats")):
                raise ValueError(f"object metadata changed: {name}")
            return _chunks.read(folder, info, start, stop)
        return np.load(folder / "audio.npy", mmap_mode="r", allow_pickle=False)[:, start:stop]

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
        from . import _checkpoints, _chunks, _planning
        m = self.manifest
        project = load(self.project)
        files = snapshot_files(project)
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
            _planning.check_reference(m, node, info, recipes[node])
            meta = json.loads((base / "meta.json").read_bytes())
            if any(info.get(k) != meta.get(k) for k in ("sha256", "state_sha256", "stats",
                                                        "checkpoints", "recipe", "chunks")):
                raise ValueError(f"object metadata changed: {node}")
            _checkpoints.check_contract(meta, project["nodes"][node], m["frames"], recipes[node])
            _checkpoints.verify(base, meta)
            if "chunks" in meta:
                if (base / "audio.npy").exists():
                    raise ValueError(f"ambiguous audio layout: {node}")
                _chunks.verify(base, meta)
            elif sha(base / "audio.npy") != info["sha256"]:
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


def render(project, *, root=None, store=".airlathe", targets=None, fresh=False, retain="all",
           timeout=120, memory_mb=2048, base=None):
    """Commit a trusted project. Pass base=run for incremental DSP. fresh=True bypasses reuse."""
    from contextlib import ExitStack
    start = time.perf_counter()
    if not isinstance(project, dict):
        if root is None:
            root = Path(project).resolve().parent
        project = load(project)
    validate(project, targets)
    store = Path(store).resolve()
    prior = _base_path(base) if base is not None and not fresh else None
    request = dict(action="render", project=project, root=str(Path(root or ".").resolve()),
                   store=str(store), targets=targets, fresh=fresh, retain=retention(retain), base=prior)
    with ExitStack() as locks:
        locks.enter_context(guard(store))
        if prior and Path(prior).parent.parent != store:
            locks.enter_context(guard(Path(prior).parent.parent, create=False))
        manifest = call(request, timeout, memory_mb)
        manifest["wall_seconds"] = time.perf_counter()-start
        path = store / "runs" / (uuid.uuid4().hex + ".json")
        atomic_write(path, canonical(manifest))
        return Render(path)


def inspect_project(project, *, targets=None):
    """Inspect declared paths and executable nodes without following any project references."""
    if not isinstance(project, dict):
        project = _load_project(Path(project))
    order = validate(project, targets)
    selected = set(order)
    nodes = project["nodes"]
    code = []
    for name, spec in nodes.items():
        if spec["op"] in ("python", "plugin"):
            code.append(dict(node=name, op=spec["op"], selected=name in selected,
                             path=spec.get("source", spec.get("path")),
                             files=spec.get("files", {})))
    return dict(policy="inspect", executed=False, project_sha256=digest(project),
                rate=project["rate"], frames=project["frames"], order=order,
                files=sorted(snapshot_files(project)), attachments=project.get("attachments", {}),
                executable=code, declared_ops=sorted({n["op"] for n in nodes.values()}),
                warning="Declarations only. Files and undeclared imports have not been reviewed.")


def run(project, *, policy="inspect", **options):
    """Choose inspect (default), sandboxed (ephemeral Preview), or trusted (committed Render)."""
    if policy == "inspect":
        return inspect_project(project, **options)
    if policy == "sandboxed":
        return sandbox(project, **options)
    if policy == "trusted":
        return render(project, **options)
    raise ValueError("policy must be inspect, sandboxed or trusted")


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
    api = [run, inspect_project, sandbox, render, batch, plan, preview, open_run, probe, scan,
           validate, save, load, inventory, collect,
           Render.audition, Audition.preview, Preview.audio, Preview.export,
           Render.audio, Render.export, Render.state, Render.checkpoint, Render.checkout, Render.verify, Context.curve,
           Context.module, network.Node, network.run,
           audio.info, audio.read, audio.write, audio.compare, audio.analyze, midi.read, midi.write,
           devices, perform, play, record, rehearse, Session.running, Session.stop, Session.wait,
           Session.status, Session.set, Session.replace, Session.read_tap, Session.seek,
           backing_slices, performance_project, monitor_project]

    def api_name(f):
        # The public sandbox function occupies the implementation module's name.
        if f is sandbox:
            return f"{__name__}.sandbox"
        return f"{f.__module__}.{f.__qualname__}"

    return dict(schema=json.loads(Path(__file__).with_name("project.schema.json").read_bytes()),
                example={"version":1, "rate":48000, "frames":48000, "output":"osc",
                         "nodes":{"osc":{"op":"python", "source":"waveform.py"}}},
                example_files={"waveform.py": "import numpy as np\ndef process(c):\n"
                               "    return .1*np.sin(2*np.pi*220*np.arange(c.frames)/c.rate)\n"},
                api={api_name(f): dict(signature=str(inspect.signature(f)), help=inspect.getdoc(f))
                     for f in api}, timing="integer sample frames",
                processing="Rust runs Live and Batch. Python hosts custom processors in Batch and monitor workers.",
                live=dict(schema="#/schema/$defs/graph", batch_node="#/schema/$defs/patch",
                          example={"nodes":{"hz":{"op":"control","value":220},
                                            "wave":{"op":"sine","hz":"hz"},
                                            "level":{"op":"control","value":0.05},
                                            "out":{"op":"mul","a":"wave","b":"level"}},
                                   "outputs":["out"]},
                          test="python examples/live_patch.py uses synthetic audio without device access",
                          hardware="perform and play use output. record uses input plus output with graph.",
                          ports="input after optional monitor effects and raw backing, zero based. Mono output can broadcast.",
                          timing="set, replace and seek use absolute output frames in nondecreasing order",
                          controls="wait=False returns a Session. Queue acknowledgments precede application.",
                          ramps="0 steps immediately. N starts with 1/N and reaches target on sample N.",
                          taps="declare up to 16 node names before startup. read_tap reads up to 65536 frames.",
                          limits="16 MiB per message, 1024 nodes, 256 outputs, 1000000 events, 4194304 delay samples, "
                                 "256 queued edits, 65536 accepted edits totaling 16 MiB per session",
                          replacement="one at a time, new DSP state, absolute control timeline, active graph taps",
                          replay="performance_project(report, source=..., backing=...) compiles a graph performance",
                          scope="Rust graph callback. Optional trusted 512-frame Python and CLAP input monitor worker."),
                execution=dict(modes={"Live":"device clock", "Batch":"compute at available speed"},
                               core=dict(language="Rust", required=True, present=_mix.LIBRARY.is_file(),
                                         project_json_depth=128,
                                         build="cargo build --manifest-path core/Cargo.toml --release --locked",
                                         standalone=["check", "plan", "render", "preview", "verify", "export"],
                                         native_nodes=["mix", "sample", "patch", "plugin"],
                                         policy="The standalone CLI runs trusted plugin jobs in a Rust worker "
                                                "with a 120 second default deadline. Use Python for memory "
                                                "limits and custom processors."),
                               plan="plan(project, base=run) estimates full work. Add start and stop or windows for preview.",
                               actions=["skip", "read", "compute", "full"],
                               preview="preview(project, start=0, stop=4800) returns ephemeral targets",
                               audition="run.audition().preview(edited_dict, start=0, stop=4800) pins files",
                               windows="plan, preview and Audition.preview accept windows=[(start, stop), ...] "
                                       "in place of endpoints. One job, shared targets and limits, "
                                       "PreviewBatch clips in request order, including duplicates.",
                               capabilities="Python opts into range=true or a fixed block size in frames",
                               block=dict(block="positive integer frames, last block may be shorter",
                                          returns="(audio, state_bytes), initially b''",
                                          checkpoint_every="optional positive block count between saved states",
                                          lookahead="future input frames only, clipped at project end",
                                          resume="pass base=run to preview or render, CLI --base RUN.json",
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
                               route="1 to 65536 backing [start, stop) frame pairs for play, record and rehearse",
                               observation="backing_slices(report) yields [output start, output stop, backing offset]",
                               alignment="backing position, elapsed output and dry capture have separate clocks"),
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
                         audio="audio(node=None, start=0, stop=None) reads a named signal or first target",
                         state="state(node) returns captured bytes or None",
                         checkpoint="checkpoint(node, frame) reads verified state before a saved frame",
                         default_store=".airlathe", error="WorkerError or CLI exit 1 with JSON stderr"),
                plugins={"CLAP": "effects, plain step changes",
                         "vst3_build_present": vst3.available(),
                         "VST3": "optional Windows x64 build, matching single buses, normalized steps"},
                storage=dict(layout="signals longer than one second use shared one-second SHA-256 chunks",
                             resume="render(project, base=run) reuses proven prefixes, fresh=True forces DSP",
                             budget="inventory(store, budget_bytes=N) reports excess without eviction",
                             collection="collect(store, retire=[run.path]) previews removal. apply=True deletes."),
                policies=dict(default="run(project) inspects declarations only",
                              inspect="inspect_project(project) reads only project JSON",
                              sandboxed="sandbox(project, image=...) returns isolated audio, no host cache",
                              trusted="render, preview, batch and probe can execute arbitrary local code"),
                security="Inspect first. sandbox requires a pinned local image and never falls back to trusted mode.")
