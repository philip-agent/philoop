# Listen while a song changes

Open a trusted [workspace](workspace.md) with one long-lived listener.
Edit the same workspace from another process. The listener follows
committed changes, including undo and redo. The updated project can
execute Python and native plugins with local permissions. Trust all
writers and their inputs before starting.

## Hear a loop

The following Windows example starts FFplay on the default audio output.
It needs `ffplay` on the executable search path. Substitute your database
path and a region in your score. A fresh run of
`.\endpin.cmd script examples/shared.py` creates a `song.sqlite` beside
the printed file, with a region named `answer`.

~~~powershell
.\endpin.cmd listen path\to\song.sqlite --region answer --loop
~~~

Use `python -m endpin listen` on other platforms. Press Ctrl+C to stop.
Omit `--loop` to play once. Omit the region to play the entire song.
For an exact window, replace `--region answer` with
`--start 48000 --stop 96000`. The stop frame is exclusive.

* `--fade 128` sets the transition length in frames.
* `--quantum 1` permits a switch at the next available frame. Use
  the length of a repeating region in frames to switch at loop boundaries.
* `--block 512` sets the maximum frames per write. Smaller blocks give
  the receiving host more opportunities to pick up prepared changes.
* `--position 72000` starts at an absolute frame within the song or
  selected region. A loop still wraps to the start of the region.
* `--initial-frames 48000` prepares up to 48,000 frames before startup,
  then [continues in the background](playback.md). A short initial
  window can run dry before the next one is ready. Use `--no-full` to
  reject processors that require a full timeline for a partial request.
* `--store PATH` selects the Airlathe store.

The listener uses one output-only process and a raw PCM pipe. It opens
no input device. While a new render is pending or fails, the previous
audio continues. Watch stderr for errors. FFplay controls its device
and buffering. The sender aims to stay about 100 ms ahead, plus one
block, to avoid filling the player with seconds of old audio. The output
host can add further delay. Frames written to a pipe are evidence of
what was supplied to the host. Measuring what actually played requires
separate observation at the output.

## Supply another host

Use `--stdout` to skip FFplay and send only interleaved stereo float32
samples in little-endian order, left first, at the project's sample rate.
There is no header. Read the rate from `workspace show` under
`project.rate`. Supply a binary pipe or file. Some shells convert a
pipeline to text, so use a binary subprocess stream for portability.
This example saves one pass without using any devices.

~~~python
import subprocess
import sys

with open("answer.f32le", "xb") as output:
    subprocess.run([sys.executable, "-m", "endpin", "listen", "song.sqlite",
                    "--stdout", "--region", "answer"], stdout=output, check=True)
~~~

In this mode downstream reads set the pace. A regular file can consume
the entire song faster than a person can edit it. Avoid looping to a
file without a limit. For a host in the same process, use
`endpin.Playback` directly and consume blocks as the host needs them.
