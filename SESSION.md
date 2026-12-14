# Desktop session checks

Roomful owns gesture boundaries and the displayed selection. Endpin owns musical edits, tempo conversion, visits, transport and workspace history. The desktop consumes only the public `endpin-session` crate. It supplies two reviewed hashes for the LF and CRLF forms of the bundled Python instrument file. The corresponding host implementation is in `src/starter.rs`. Its built-in delays use Endpin's exposed effect interface. A different file with the same name remains a different processor.

## Runtime boundaries

- Cold import and verification require Python. Once the session is open, a Rust worker sends edit and transport commands to Endpin. Normal gestures, seeking and audio blocks do not use the authoring subprocess. The worker polls Endpin even under continuous input. Stop latches directly from the desktop input hook, before messages are drained. A request carries the Stop epoch captured at enqueue, including during startup. A blocked operating-system event loop can still delay delivery of input.
- The working score, the audible position and the last confirmed workspace token have separate lifetimes. The musician can inspect and change individual objects while hearing a tentative edit. Motions replace the same gesture. Release submits the final group once. Escape or loss of the pointer cancels it. The initial and final preview can agree, so display reconciliation uses the union of touched object IDs even when the release diff is empty.
- Endpin returns the affected objects with resolved spans. Existing notes update their time index in place. A clip move reuses its waveform. A gain edit leaves note indexes untouched. Dense overview meshes are cached per lane. Zoom in to inspect note shapes. Structural changes, changed waveform sources and recovery can request a complete projection. Opening a new project, importing WAV files and editing section definitions use the Python authoring workflow.
- Each window has a fresh actor. The session targets its own conditional group for Undo and Redo. A generation change invalidates old gestures. On an uncertain write the window retains the operation ID until delivery of the receipt. Reopening checks Endpin for that exact ID without submitting the operation again. This journal is in memory. After a process crash inspect the durable project and history. No recorded source is overwritten by a drag or an erase.
- Explicit offline export and agent listening remain separate. The desktop pipe rejects Play, pitch, seek, audition and ordinary edits. The integrated suite opens an unregistered Python instrument, observes a processor-specific Play error, edits the score and exports it through Endpin. File-only authoring and previews do not require the desktop.

## Run locally

Follow the [build instructions](README.md) and use a private virtual environment. For custom layouts point `ROOMFUL_PYTHON` at the matching interpreter. Tests create synthetic files and Night Bloom in temporary directories. They exercise the desktop's own egui handlers, the public native session and real device-free engine output. No microphone, speaker, visible app or harness is required.

```sh
python -m unittest discover -v
cargo test --release --locked --config target/local.toml
cargo clippy --release --locked --config target/local.toml --all-targets -- -D warnings
cargo test --release --locked --config target/local.toml rehearsal::timing:: -- --ignored --nocapture --test-threads=1
```

The last command is opt-in. It includes sustained CPU work. Avoid concurrent builds for comparisons. The threaded output runs independently of UI frames, test captures and saves. Manual pulls check exact positions and silence after the Stop latch. The two outputs answer different questions.

## Desktop review follow-up

Roomful `90b02a2e9c797741c52726c2a791962a024a2dcc` follows the reviewed base `1996d5b700e167789a83a172b31e52460415d164`. The 14 December follow-up used clean Endpin `f2505aae887c690e76c2ac5372c3f5768e6fe66f` and Airlathe `aeaed08af0b363814b8dfe39f122d78b64db33eb`. Cargo resolved both local source overrides and rebuilt both libraries for the desktop. The private Python package used all three Windows release artifacts below. Standard and isolated Python both loaded the DLL from that package.

| File | SHA-256 |
| --- | --- |
| airlathe_core.dll | `586C7FEC57454E044DD618B1A316510AF7DC7F497596AF06B92AB03C6F91A05F` |
| airlathe.exe | `B285922DD920997D566C4EC351D0F923D85ED090693A20132C3D3EA6F086EE2E` |
| airlathe-audio.exe | `32E8165EEB254E38A348224ACC4FAC1666B1486D228E626640D9D86A79B13D6C` |

The locked release build, Clippy with warnings denied, format check, 51 Rust tests, 49 Python tests and `python -m pip check` passed. The test interpreter's shared package search path exposed an old setuptools during an initial wheel attempt. A separate build using `python -m pip wheel --no-deps . -w target/wheels` in the private project environment passed. Contents included the current bridge and instrument source and excluded the removed transport module.

- Legacy copies used Endpin's format 1 creator with input retention disabled. A WAV used only in redo history exercised the historical archive. Opening, playback, explicit export, a no-op, Escape and declining the release left the database byte-identical. Approval kept the release, saved it once, preserved the old redo branch in a format 1 recovery copy, and allowed recovery of verified audio and code. Another writer, a changed file manifest and a reply for a previous gesture could not authorize a new release. Changing an active file before the write rolled back the database and left the unconfirmed edit available in the window.
- Two genuine bridge replies were delivered on different frames. The editor admitted no fader click between them. The last successful project received the next edit, even when the second load failed. Separate readers checked all three files. In a hidden child process a stalled session received Close and a release to gain 0.32 in one frame. Close was deferred. After process exit an independent Endpin reader saw one saved change and the intended gain.
- Space repeats stayed silent during playback and queued startup until a new physical press. A cancelled handle drag restored the original cue and passage. Three queued single-frame nudges moved a beat note from frame 24,000 to 24,003, including after reopening. A first gain change created a missing backing row, and Undo removed it.
- An offline Python instrument accepted pencil input with headphones enabled. Standalone listening worked and a failed audition preserved a pending stroke. The DOUBLE WAV case supplied temporary paths in place of the operating-system chooser. Sidebar input, Space, Ctrl+E and the pencil eraser drove import, monitoring, export and removal. The copied file remained byte-identical. After removal all 128 compared frames matched the original signal exactly. Night Bloom's maximum absolute error across 1,706,667 frames was 0.000000089407.

The three paced tests remain separate. No stress timing run was made for these review commits. All timing tables below refer to earlier builds. To repeat the scale, idle and pan matrix and continuous gain checks together during an isolated window, run the final command under **Run locally**. None of these tests starts a physical device or establishes hardware startup reliability.

## Keyboard and Stop recheck

On `2eba722d2d25e5a146e088cab5e2c354f295dc4f`, six of the first seven new input tests failed. A pitch adjustment made during playback could start a tone after Stop, and three Right taps in one frame moved the note by just one sample. The session now receives the listening decision with the original adjustment. It checks the Stop epoch before preparing and sounding the pitch. Applying a reply to the display never starts a reference tone. Each keydown uses its own modifiers and moves the current selection one step at a time.

Run the focused suite with `cargo test --release --locked --config target/local.toml rehearsal::keys`. It drives the desktop through egui with synthetic files and manual output.

- Space and the Stop button each gave silence in the first 128 frames and the following 9,600 frames, both with the worker stalled and with its reply waiting for the UI. The display stayed stopped at the cue. A fresh listening request sounded, and reopening showed one saved change from pitch 60 to 61.
- A queued pitch request followed by Play and Stop also stayed silent. Enabling the headphones after an adjustment did not retroactively request a tone.
- Three Right taps in a single frame moved the beat note from frame 24,000 to 24,003. Mixed modifiers, held-key repeat, release, transposition and direction changes at the left boundary of a clip were checked separately.

Both functional runs used isolated Endpin `f2505aae887c690e76c2ac5372c3f5768e6fe66f`. The first used archived Airlathe `aeaed08af0b363814b8dfe39f122d78b64db33eb` and the three matching binaries listed above. The second rebuilt the Rust libraries with local Airlathe `4c08c9a60ffba4901d8fc0f79f4a49e3fa69f249`. The isolated Python package for this second run used the following verified SHA-256 hashes.

| File | SHA-256 |
| --- | --- |
| airlathe_core.dll | `8787D84A35CC5B34D2BBFDA896F6CDA6F1A52FE8EBF67E2EBD5F61A884D308E9` |
| airlathe.exe | `5504A1B422A9C3F15AF6D58CE7BC391FCEEDA36B92CEC67C4F15CF1745D86980` |
| airlathe-audio.exe | `876B4F4EFBA47D8EC0F4F078004F40E0614851021AE13AEBAD7B75EBE7B54F3E` |

Each run passed the nine keyboard checks as part of 60 release tests, all 49 Python tests, the format check, Clippy with warnings denied, release build, package dependency check and wheel build. The three opt-in timing tests were skipped. No new performance or hardware measurements were made.

## Following a legacy writer

The ordinary release suite checks that a structural reset refreshes the track list, name, gain, clip span and section, then checks the new audio on Space. Two additional compatibility tests need a trusted historical writer. Set `ROOMFUL_LEGACY_ENDPIN` to a directory containing the `endpin` package from Endpin `27f15967a2f877148cd417eed1729bd99b6966b0`. A Git archive of that package is sufficient. Keep the current packages in the desktop environment. Run only this group with

```sh
cargo test --release --locked --config target/local.toml rehearsal::sync:: -- --include-ignored --nocapture
```

The checks use public workspace edits on synthetic format 1 copies. The historical writer can remove the only stereo source feeding a channel swap. During playback, an external commit that also changed gain to 0.3 reached the display while the channel error was visible. With the broken layout already open, separate gain and repair commits reached the desktop both in separate frames and together in one frame. The latter run observed one native change for the pair. Space prepared playback again in the same session. All 512 restored stereo frames matched [0.3, 0.225] within 0.000001. The desktop left the file byte-identical to the last peer write at each check.

This run used the Roomful runtime at `1f86100c4e73f1da4a2955e7d876159ec839ab93` linked to Endpin `5c0888dcc9ebf03357cec64d19eb3ad451158fd7` and Airlathe `4c08c9a60ffba4901d8fc0f79f4a49e3fa69f249`. Both Python import modes used the isolated packages and the Airlathe hashes in the keyboard recheck. The Endpin DLL matched SHA-256 `28496644DC4589C7A336DFD0CE220129150E9D058BF191B9D82AE4A808CAC9A1`. These checks use manual output. The earlier paced results below belong to their original builds.

The run passed 61 ordinary release tests, both additional historical cases, 49 Python tests, formatting, Clippy with warnings denied, the release build, package dependency checks and the wheel build. The first attempt at holding a frame for both peer writes timed out because the test sent inspection requests more frequently than the idle poll. The harness now leaves time for that poll. No production polling interval changed.

## Measurement method

All observations below are device-free Windows release runs on 14 December 2026. They measure software output, with neither speaker latency nor window-system event delivery. The harness runs headless egui layout and input, without a GPU present. Timing is measured from submitting the input frame until the test receives matching samples. The observer can add queueing and polling delay. A fader threshold crossing is an upper bound on first sample change. Save receipt means the desktop worker observed a durable acknowledgement. UI means the editor consumed it. Neither measures screen presentation.

The scale fixture adds 1,000, 10,000 or 50,000 future notes to a project with one note and two WAVs. The first 4,096 frames loop with exactly two active WAVs. No future events are removed to measure gain. There are 144 motions in 24 drags, 24 following presses, 101 Stops, 23 ordinary release measurements and a separate two-second SQLite lock. Initial press, motion and Play are single observations. Play starts from an open, verified workspace. Cold authoring and import are additional costs.

Night Bloom has 236 notes and five WAV placements. Counting release intervals, up to three Keys, eight Pad, one Bass and two Pluck notes overlap, plus two WAVs. Delay taps are separate from those voices. The three-event baseline has one Pluck and two WAVs, with at most two concurrent sources. Its two-second span plays three times. For controlled drags, panning Glass Keys to the right leaves its right gain unchanged. Compare the whole right channel against explicit Endpin preview after playback, and both channels when idle. The separate full-song level test reports UI and queue cost under two arithmetic loads.

Paced output invokes the engine processing loop on a dedicated thread. Device handoff and the hardware callback are outside this test. Each 128-frame block at 48 kHz has a 2.666667 ms period. The scheduled start advances by exactly one period even on overrun. A deadline is missed if the active block ends after its scheduled start plus one period. A late wake can cause consecutive misses as the sink catches up. It does not skip those blocks. The timing snapshot assigns each miss exclusively to wake already past due, engine processing crossing the deadline, or capture-ring copy crossing it. Processing over budget separately counts engine elapsed time longer than one period. Elapsed times include descheduling. Wake gap is the interval between successive actual wakes. Reading the ring and comparing samples happen outside this interval's engine work. Worker queue wait includes scheduling and any earlier commands. It does not isolate operating-system lock waits.

## Development runs before the timing breakdown

Two runs used the native sibling worktrees during development. Airlathe then reported aggregate misses. Do not attribute these earlier misses to an individual phase. Latencies in milliseconds, with pairs showing percentile / maximum. Initial columns are Play, first press and first motion. The writer lock took 2.05–2.23 seconds to reach the saved UI state.

| Run | Future notes | Initial | Next p95 | Motion p95 | Stop p99 | Save p95 | UI p95 | Queue p95 | Missed |
| --- | ---: | --- | --- | --- | --- | --- | --- | --- | ---: |
| A | 1k | 14.00 / 2.70 / 2.84 | 2.61 / 2.68 | 3.27 / 3.80 | 3.60 / 3.61 | 21.24 / 21.67 | 22.67 / 23.17 | .017 / .054 | 0 |
| A | 10k | 33.12 / 3.22 / 2.82 | 2.95 / 3.04 | 3.15 / 3.38 | 3.18 / 3.29 | 32.67 / 33.86 | 34.22 / 35.89 | .017 / .069 | 0 |
| A | 50k | 91.08 / 4.73 / 4.06 | 5.05 / 5.09 | 5.11 / 5.53 | 4.56 / 4.61 | 27.53 / 40.99 | 31.62 / 45.46 | .015 / .171 | 0 |
| B | 1k | 14.14 / 3.33 / 2.41 | 2.91 / 3.14 | 2.99 / 3.55 | 3.11 / 3.21 | 21.92 / 52.15 | 23.41 / 53.28 | .015 / .545 | 0 |
| B | 10k | 24.74 / 1.51 / 2.79 | 2.93 / 3.21 | 3.11 / 3.78 | 2.97 / 3.03 | 20.63 / 22.71 | 22.24 / 24.35 | .016 / .022 | 0 |
| B | 50k | 88.66 / 8.99 / 12.08 | 14.59 / 15.68 | 15.23 / 29.65 | 2.89 / 3.02 | 51.61 / 189.93 | 53.14 / 191.72 | .018 / 11.08 | 461 |

Run B also measured Night Bloom with two CPU loads. Play to PCM was 24.53 ms. Across 2,000 drag frames, frame time p95 / maximum was .350 / 29.636 ms and control queue .017 / 29.950 ms. The engine reported **748 missed blocks**. Both runs reported zero gaps and no dropped capture samples. The timing tests report deadlines separately from their functional assertions. Passing functional tests does not establish deadline readiness.

## Controlled comparison with the timing snapshot

The other two build workers paused heavy work. Every case below used a fresh session and identical deadlines. Idle means no gestures, while egui and capture observation still ran at a nominal 60 Hz. Load means two identical arithmetic threads. The observer measures its own capture round trip including wait behind startup. One UI interval was skipped in each full-song comparison. Audio output ran independently. Durations in this table are maxima in nanoseconds.

| Input | Load | Active / total | Late before / process / capture | Streaks / longest | Wake gap | Wake lateness | Engine | Ring copy | Over budget |
| --- | --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | No | 2250 / 2307 | 0 / 0 / 0 | 0 / 0 | 3217800 | 567018 | 64000 | 23500 | 0 |
| Night Bloom idle | No | 13334 / 13357 | 0 / 0 / 0 | 0 / 0 | 4384000 | 1737886 | 1846800 | 87400 | 0 |
| Night Bloom pan | No | 13334 / 13382 | 0 / 1 / 0 | 1 / 1 | 5218200 | 2628338 | 503600 | 23300 | 0 |
| Baseline | Yes | 2250 / 2263 | 0 / 0 / 0 | 0 / 0 | 2931600 | 311139 | 59200 | 12800 | 0 |
| Night Bloom idle | Yes | 13334 / 13357 | 1 / 0 / 0 | 1 / 1 | 5382400 | 2715789 | 1274400 | 182500 | 0 |
| Night Bloom pan | Yes | 13334 / 13357 | 0 / 0 / 0 | 0 / 0 | 4811700 | 2145131 | 212400 | 10100 | 0 |

No audio blocks were skipped. No gaps, capture loss or right-channel mismatches above 0.000002. The unedited left channels also matched. Pan changed 1,706,543 and 1,706,545 left samples respectively. Post-run comparison took 0.23–1.46 ms total per case. Control queue p95 / maximum for the pan runs was .018 / 22.601 ms without load and .015 / 26.287 ms with load. Observer round trips were .043 / 22.573 and .034 / 26.219 ms. Frame p95 / maximum was .351 / .741 and .279 / .422 ms.

One miss occurred before processing began. Another crossed the deadline during processing even though every processing interval was under one period. Large wake lateness can leave too little slack for ordinary work. The independent aggregate maxima do not identify the same block or prove a particular system cause. These comparisons did not reproduce the long streaks suspected in run B.

## Quiet scale repeat

The same timing build ran the scale cases with no active deadline misses, over-budget blocks, gaps or capture drops. Active / total block counts were 1430 / 2183, 1386 / 2134 and 1387 / 2161. Maximum wake gaps in ms were 3.290, 3.192 and 3.227. Maximum lateness was .623, .592 and .560. Maximum engine processing was .0848, .0771 and .0374. Maximum ring copy was .0100, .0090 and .0088. Initial fixture creation plus cold verification and open took 1.04, 5.82 and 30.52 seconds. Release to UI during the lock took 2.108, 2.082 and 2.088 seconds. Timings below use the same definitions as the development table.

| Future notes | Initial ms | Next p95 / max | Motion p95 / max | Stop p99 / max | Save p95 / max | UI p95 / max | Queue p95 / max |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1k | 11.11 / 3.15 / 2.80 | 2.80 / 2.80 | 2.90 / 3.34 | 2.86 / 2.90 | 21.32 / 129.12 | 22.90 / 130.65 | .013 / .021 |
| 10k | 24.44 / 1.31 / 2.63 | 3.30 / 3.76 | 2.86 / 3.65 | 2.91 / 3.18 | 20.12 / 20.39 | 21.40 / 21.86 | .015 / .103 |
| 50k | 85.89 / 1.43 / 2.26 | 3.26 / 3.29 | 2.85 / 3.13 | 2.78 / 2.86 | 21.14 / 22.73 | 22.75 / 22.98 | .013 / .026 |

A supplemental continuous level drag under the same two CPU loads recorded 10 aggregate misses in the quiet window, with zero gaps and capture losses. That executable did not yet print the timing snapshot for this supplemental case. Play to PCM was 24.453 ms, and 2,029 drag frames took .288 ms p95 and .461 ms maximum. Control wait was .016 ms p95 and 5.634 ms maximum. The separate pan comparison above captured all timing phases.

## Final continuous gain repeat

The isolated repeat used clean Endpin `27f15967a2f877148cd417eed1729bd99b6966b0` and Airlathe `ad72004cabaa77c79717c2b8d7c44ffa8b9daced`. Cargo resolved both 0.1.0 crates to those local sources. Python and its isolated mode resolved the matching source trees. On Windows the three release SHA-256 hashes were verified together before running.

| File | SHA-256 |
| --- | --- |
| airlathe_core.dll | `1260BB2004A6BC5C73B5D2F14A226BD13D463C81ABFB54D40FE5A35A115D84B0` |
| airlathe.exe | `47B31AB45751DCC34DC47D0EB0DF38B2B8AA354CD73C98A771E058E918E26454` |
| airlathe-audio.exe | `9876D9C145721B21FB59408CF9FA26312E3878B4F920E7AB779687FA34693928` |

Run `cargo test --release --locked --config target/local.toml paced_night_bloom -- --ignored --nocapture --test-threads=1` for this case alone. The same two CPU loads ran with the same gain motion. Space to first audible PCM took 24.593 ms. The 2,029 drag frames covered 1,657,984 captured frames, peaking at .780959. The 1,708,160 output frames included 1,152 before Play. Endpin reached project frame 1,706,667 with version 2,031 applied and saved and zero pending. All project samples were finite, with no full silent blocks, gaps, skipped blocks or dropped capture frames. The pan comparison above provides the independent-channel check.

| Measurement in ms | Median | p95 | p99 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| Input frame | .213 | .321 | .415 | .649 |
| Read capture through control worker | .024 | .032 | .041 | .195 |
| Wait for control worker, 2,031 samples | .011 | .015 | .020 | .223 |

There were 13,334 active blocks of 13,345 total. Misses before processing, during processing and during capture were all zero. Over-budget count, streaks and longest streak were zero. Maximum wake gap was 4,734,600 ns and maximum wake lateness 2,067,985 ns. Engine processing took 891,921,500 ns total and 326,300 ns maximum. Ring copy took 2,879,900 ns total and 15,300 ns maximum. After the load finished, Stop and joining the native worker took 4.527 ms. Closing the authoring pipe and waiting for a successful child exit took another 16.181 ms. Total teardown including removal of the test workspace took 23.133 ms.

The final gain repeat met the block deadline throughout this run. Earlier missed deadlines remain unresolved. Only the continuous gain case was repeated on these final commits. This is insufficient to guarantee a zero-miss rate under competing workloads or on audio hardware.

## Release checks and limits

Roomful started at `74efd7f590768ccda8ae0de180ab61815cceab4e`. The product and test commit is `d73c00dd697e180ede2d35aef1ef03b934b01b62`. The checks used the Endpin and Airlathe commits listed above, before any subsequent upstream review changes. The final gain measurement preceded a follow-up change to update the note pick and duration indexes on erase and preserve overlapping notes' stacking order. The regular suite ran again after that change and the addition of the external-writer sample assertion. The earlier scale and matrix observations used development worktrees and should not be ascribed to these three release commits.

- `cargo build --release --locked --config target/local.toml`, the locked release test suite, Clippy with warnings denied and the format check passed. The release suite passed 36 tests with the three timing tests opt-in. The Python suite passed 49 tests. `python -m pip wheel --no-deps . -w target/wheels` built the authoring wheel, and `python -m pip check` reported no broken requirements. The desktop binary and output helper are built separately.
- Manual output matched the 1,706,667-frame Night Bloom reference within 0.000000089407 absolute error. Repeated visits, the selection loop and the within-visit seek matched exactly. Moving a sounding WAV and rescheduling a future note removed the old attack while the independent channel remained exact. The tail comparison's maximum absolute error was below 0.000000000233.
- Under a two-second writer lock a second adjustment and targeted Undo remained pending, and Stop reached the first writable silent block in .1734 ms in the last manual run. Two external gain edits reached the UI 51.96 and 60.54 ms after the reader received the writer's save notification. This excludes launch and save time and includes UI polling. The next manually requested block reflected both writers. Undo and Redo preserved the unrelated writer, and an overlapping edit produced a conflict. Recovery checked a lost receipt without reapplying the operation.
- The unsupported instrument test preserved the custom Python file and its parameter through a gain edit, publication and explicit WAV export. Other processor graphs and physical device startup, transport, underruns and latency were not exercised. The window was never displayed. The application and fixture helpers use hidden Windows child processes with pipes for noninteractive work. The test harness does not measure the system's delivery of mouse, keyboard or window events.
- Structural edits and changed audio sources may trigger a full display refresh or break the current Undo chain. Seeking across discontinuities can reset effect history. The session reports these capabilities separately from offline work. Do not use these measurements as evidence that every workload meets the audio deadline.
