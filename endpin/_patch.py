"""Run the Live graph compiler and DSP in the Batch worker's process group."""

import json
import subprocess
import tempfile
from pathlib import Path

from . import audio, transport
from .project import canonical, sha


def prepare(project, order, job=None):
    """Only requested patch nodes require a local Rust build, including in plans."""
    if any(project["nodes"][name]["op"] == "patch" for name in order):
        return Runtime(job)


class Runtime:
    def __init__(self, job):
        self.job = job
        self.binary = transport._binary()
        self.sha256 = sha(self.binary)

    def __call__(self, c, graph, edits=None, input_gaps=None):
        if self.job is None or c.frames != c.project_frames:
            raise ValueError("patch requires a full timeline in an isolated worker")
        # The parent owns the job directory, including cleanup on timeout or crash.
        with tempfile.TemporaryDirectory(dir=self.job) as tmp:
            output = Path(tmp) / "output.wav"
            request = dict(graph=graph, rate=c.rate, frames=c.frames,
                           input=None, backing=None, output=str(output))
            if edits:
                request["edits"] = edits
            if input_gaps:
                request["input_gaps"] = input_gaps
            for port, signal in c.inputs.items():
                # Reject oversized sources before serializing a full extra copy.
                if len(signal) > 256 or signal.size > 128 * 1024 * 1024:
                    raise ValueError(f"patch {port} exceeds 256 channels or 512 MiB")
                if c.rate * len(signal) * 4 >= 2**32:
                    raise ValueError(f"patch {port} exceeds the WAV byte rate limit")
                request[port] = str(audio.write(Path(tmp) / f"{port}.wav", signal, c.rate))
            result = subprocess.run([self.binary, "process"], input=canonical(request) + b"\n",
                                    capture_output=True)
            if result.returncode:
                error = result.stderr.decode("utf8", "replace").strip()
                raise RuntimeError(error or f"patch process exited with status {result.returncode}")
            if sha(self.binary) != self.sha256:
                raise RuntimeError("endpin-audio changed during processing, retry the render")
            report = json.loads(result.stdout)
            channels = len(graph["outputs"])
            layout = report["rate"], report["frames"], report["channels"]
            if layout != (c.rate, c.frames, channels):
                raise ValueError(f"{c.name}: invalid patch report")
            rate, signal = audio.read(output)
            if rate != c.rate or signal.shape != (channels, c.frames):
                raise ValueError(f"{c.name}: patch output differs from the requested layout")
            return signal
