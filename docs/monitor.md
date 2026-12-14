# Monitor a dry take through a processor chain

Keep the recorded input independent of the sound used to perform. A list of
inserts can run on the incoming signal during `record` and `rehearse`. Airlathe
stores the chain in the take report. Use the same declarations on the dry
take in Batch to check the sound, change an effect or compare wet and dry.

These calls execute **trusted local code** with your permissions. The insert
worker runs in a separate process and has no security sandbox. Rust runs the
chain, handles the audio pipes and hosts CLAP effects. A CLAP-only chain
uses the Rust audio program's worker. Mixed chains use the same Rust loop
inside a Python worker, which supplies callbacks for its Python processors.
Both workers reserve private pipes for audio so processor diagnostics cannot
enter the monitor signal.
Use the following device-free check before trying an effect on hardware.

## Rehearse and compare

This example takes a stereo `source.wav` and writes new files. Put this
processor in `smooth.py` beside the WAV.

~~~python
import numpy as np

def process(c):
    x = c.inputs["audio"]
    prior = np.frombuffer(c.state, "<f4") if c.state else np.zeros(len(x), "<f4")
    y = np.empty_like(x)
    y[:, 0] = (x[:, 0] + prior) * .5
    y[:, 1:] = (x[:, 1:] + x[:, :-1]) * .5
    return y, x[:, -1].tobytes()
~~~

Run from that directory with Airlathe on the import path and the release
audio process built.

~~~python
import airlathe as ep
from airlathe import audio

effects = [{"op": "python", "source": "smooth.py", "capabilities": {"block": 512}}]
report = ep.rehearse("source.wav", "dry.wav", monitor_file="heard.wav",
                     effects=effects, root=".", output_channels=2)
fx = report["effects"]
assert report["complete"] and fx["error"] is None
assert fx["processed_frames"] == report["frames"] == fx["frames"]
assert not report["monitor_underflow_frames"] and not report["monitor_overflow_frames"]
project = ep.monitor_project(fx, "dry.wav")
ep.save(project, "inserts.json")
wet = ep.render("inserts.json", fresh=True)
rate, heard = audio.read("heard.wav")
assert rate == fx["rate"] and audio.compare(heard, wet.audio())["equal"]
~~~

## Contract and failure handling

* Supply a nonempty list of ordinary nodes without `inputs`. They process
  in list order on the capture clock, starting at frame zero. Each receives
  its predecessor on port `audio`. The generated project names the sample
  `dry` and the inserts `fx1`, `fx2` and so on. Each insert must return finite
  audio with the original channel count. Use relative source and file
  paths under `root`, which defaults to the current directory.
* Use [fixed-block Python](checkpoints.md) with `capabilities.block = 512` and
  zero lookahead. Modules, memo and explicit state persist across calls.
  Each call gets 512 frames except the shorter final block. Events, curves
  and initial state follow the Batch contract. This path writes no checkpoints.
* Use [CLAP effects](clap.md) with an absolute module path. For instance,
  append `{"op":"plugin","path":str(plugin.resolve()),"params":{"41":0.5}}`
  for the stereo fixture. One active instance processes successive blocks
  in the same offline rendering mode used in Batch, with step automation
  and optional initial `files.state`. Choose a plugin that can keep up
  with capture. A plugin requiring hard real-time mode is unsupported.
  VST3 and general full-timeline Python nodes remain available in Batch.
* In rehearsal provide `monitor_file`. With `record` choose a nonzero
  `monitor_gain` or supply a [Live graph](live.md). The inserts feed the
  graph's `input` port or the normal monitor gain and channel mapping.
  Backing audio bypasses the inserts. The transport selects block size 512.
* Hardware callbacks keep moving. Expect at least the time to gather the
  first block, plus processing, queue, device and plugin latency. A late
  or failed effect can leave silence in the input monitor while the dry
  recording continues. A startup failure can prevent the session from
  opening. Check the take report, monitor counters and the effect error
  and processed frame count separately. File rehearsal waits for effects
  to test signal equivalence independently of device timing.
* The sidecar holds the requested timeline, chain and plugin binary hashes.
  Keep the exact Python sources, assets and presets with the take. Save
  a Batch render promptly to snapshot those files. `monitor_project`
  builds the wet input signal alone, before gains, the backing mix,
  graph and transport delays. An early stop can leave a shorter dry WAV
  than the requested timeline, in which case the sample node pads with
  silence. For nondeterministic code, a reproduction check can fail even
  on the same machine. Keep the rehearsal WAV for comparison.
