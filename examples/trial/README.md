# Seven Steps Offshore

An original 16-second stereo study in 7/8, grouped 3 + 2 + 2. A synthesized kick and bass
anchor a struck-tine melody. A 24 kHz brush sample plays at varying speeds against it.
The send rises through each phrase and throws five echoes across the stereo field.
Listen for the octave lift halfway through, the brush dropping out in bar seven, and
the early cutoff that leaves room for the echoes.

## Run from the checkout root

Use the [documented CLAP fixture](../../docs/clap.md) with GCC on PATH. The first command
builds the fixture locally, writes the input WAV and editable projects, renders and compares
them, saves a preset, then launches another interpreter to verify the snapshots.
The second command repeats just the verification. The original trial used Windows, when the runtime was called Endpin. The commands below use its current name.

```powershell
.\airlathe.cmd script examples/trial/study.py
.\airlathe.cmd script examples/trial/study.py verify
```

Listen to `artifacts/local/trial/c.wav`. This directory also contains A, B, isolated
tines for all three mixes, the pinned CLAP module and a `runs.json` index into
`.airlathe/trial`. The editable graphs, processor, WAV and preset are in
`examples/trial/generated/`. Copy that directory before editing because the first
command regenerates it. To hear an edit, render the changed graph directly.

```powershell
.\airlathe.cmd render examples/trial/generated/c.json --fresh --store .airlathe/trial --wav artifacts/local/trial/edit.wav
```

## Producer trial

I started from the README, CLI and docs. The eight connected nodes are `grain` feeding
`brush`, `tines` feeding `wake`, `kick`, `bass`, the five-input `deck` and the native
`mix` effect. A uses straight eighths. B delays odd sixteenths by 560 frames, adds
quiet brush hits, changes the melodic contour and moves the third kick.

| 48 kHz stereo | Peak | RMS | Samples over full scale |
| --- | ---: | ---: | ---: |
| A | 0.701964 | 0.099623 | 0 |
| B | 0.697797 | 0.098896 | 0 |
| C | 0.749894 | 0.106280 | 0 |

A and B had identical bass. Their sample-aligned difference had RMS 0.045705 on
`tines` and 0.064101 on `mix`. To target −2.5 dBFS, I calculated a linear gain of
1.074660 using `10 ** (-2.5 / 20) / peak_b`. C sets CLAP parameter 41
to this value, leaving `deck` identical. The fourth project, `recall.json`, reproduced
C exactly from the saved eight-byte preset with no explicit gain setting.
Replaying all four snapshots in a fresh interpreter matched the project definitions,
all 32 signals sample for sample and all four plugin states byte for byte.

**Friction and scope.** About 18 grouped shell and file-edit interactions including
listening and repeat checks, then one command to reproduce. The first end-to-end
script worked. The single-line schema was unwieldy to read in a terminal. PowerShell
needed quotes around a GCC linker flag containing a comma. Recompiling to another
path changed the module hash, so the program preserves the probed binary by digest.
Snapshots still need the exact module at its absolute path. Rebuild on a new host.
The preset test covers one native gain effect. The measurement is a sample peak,
and the listening check used a mono fold-down.
