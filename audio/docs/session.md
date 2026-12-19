# Persistent stereo playback

Use one session to audition changes against continuing signals. A producer resolves
its own time units, events, stereo levels and routing before submission. The
session accepts an executable schedule in memory. Keep the editable score,
processor code, input identities and decisions separately. Philoop [projects](format.md),
[Batch](design.md) and the existing [Live transport](transport.md) work without
creating a session. A Rust kernel that needs the entire song can still be
edited, saved, inspected, rendered, verified and checked out. A failed
playback admission never prints, replaces, bypasses or changes that node.

## Bypassing an insert

The [`route_effect` operation](../../docs/agent-api.md#playlist-operations) can bypass a patch while keeping its state. The music library calls `Patch::bypass()` and submits `Edit::Patch` with the previous slot so the new slot inherits compatible history. The low-level `Edit::Bypass` operation removes the insert and discards its history.

While a live patch is parked, its dry signal passes unchanged. Each frame the session advances that patch once with silent input. Feedback rings decay on time, filter history follows silence and oscillators and automation keep running. A dry hit during bypass never enters the delayed signal. The patch costs one normal graph evaluation per sample while parked. Reconnecting requires no catch-up or file access. The change is immediate and can click if the dry and processed samples differ.

A move at the same sample transfers compatible named state. A new delay length starts with an empty line. A seek or loop restart uses normal transport reset or prepared context. Live moves require an available slot in the prepared rack. Removing a processor, replacing incompatible routing or reloading the song can retire the old graph. A later render of the saved song uses its current routing for the entire song. Record automation to preserve a timed mix decision.

## Getting started

Use a stable Rust toolchain and build both executables and the library with
`cargo build --release --locked`. For a
headless build add `--no-default-features --target-dir ../target/file-only`. Linux device builds require ALSA
development headers. Use package `philoop-engine` from the Philoop workspace's `audio`
directory. The desktop and music library inherit this path from the root manifest.

```rust
use philoop_engine::session::{Edit, Hit, Output, Session, Source, Stop};

fn example() -> anyhow::Result<()> {
    let stop = Stop::default();
    let epoch = stop.epoch(); // capture at request time
    let mut s = Session::with_stop(48000, 128, Output::Manual, stop.clone())?;
    s.pcm(8, vec![[0.25, 0.5]; 1024])?;
    s.submit(0, 1, vec![
        Edit::Bus { id: 1, parent: None, level: [1.; 2] },
        Edit::Put(Hit {
            id: 3, bus: 1, start: 0, stop: 1024, offset: 0,
            fade_in: 0, fade_out: 0, release: 0, level: [1.; 2],
            source: Source::Media(8)
        })
    ])?;
    s.play(epoch, vec![[0, 1024]], true)?;
    assert_eq!(s.pull(128)?[0], [0.25, 0.5]);
    s.submit(1, 2, vec![Edit::Level { id: 1, level: [1., 0.], ramp: 64 }])?;
    assert_eq!(s.pull(128)?[63], [0.25, 0.]);
    assert_eq!(s.status().applied_at, 128);
    stop.stop();
    assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
    Ok(())
}
```

`Session::new(rate, block, output)` creates its own handle. Clone it with
`stop_handle()`. Use a single owner for scheduling. Share `Stop` with any
thread that needs to cut output, including before startup. Only one device
session at a time may attach to a handle.

Run `philoop-render describe --section playback` to inspect limits. Rust samples are interleaved pairs of f32. All spans
are absolute integer [start, stop) frames, all identifiers are u64, and
bus, hit and media IDs have independent namespaces.

## Revisions and controls

`submit(base, revision, edits)` accepts a strictly increasing revision against
the last **accepted** revision, initially zero. A rejected revision changes
neither schedule nor base. Wait for `status().revision` to observe application.
The engine consumes an ordered batch at a writable block boundary. Multiple
revisions may apply at the same clock value. Status reports the newest one.
Keep a producer log or wait between submissions if intermediate receipts
matter. Replaying a final schedule from zero cannot recover the history of
edits heard during a gesture. The existing transport and Batch replay APIs
retain their separate applied journals and dry capture.

| Rust edit | Operation and inputs | Behavior |
| --- | --- | --- |
| `Bus` | `bus` with id, optional parent, level | Insert once. Create parents first. Unparented buses sum to stereo. |
| `Level` | `level` with id, level, optional ramp | Two linear amplitudes after the insert. Resolve pan, mute and gain into the pair. |
| `Put(Hit)` | `put` with id, bus, start, stop, media and optional offset, speed, fade_in, fade_out, release, level | Insert or replace by hit ID, including a change of start, bus, source or end. `release` counts the frames at the end that sound after the note ends. |
| `Remove(id)` | `remove` with the integer hit ID | Remove only that interval. Unknown IDs fail. |
| `Insert` | `patch` with id, graph, frames | Install a [Live graph](live.md) compiled with two inputs, no backing and stereo output. A mono output broadcasts. |
| `Insert` | `delay` with id, taps, end, optional fade | Add taps [positive frame delay, [left, right]] to the dry stereo input. Optional final fade to zero at end minus one. |
| `Control` | `control` with id, name, value and optional ramp | Set a named insert control without replacing the processor or restarting its history. |
| `Patch` | Bus ID, optional previous slot and prepared patch | Carry compatible state through a move or [temporary bypass](#bypassing-an-insert). |
| `Bypass` | `bypass` with the bus ID | Remove the insert and discard its history. |
| `Meter` | Bus ID | Measure the bus for [meters](#meters) from now on. |
| `Schedule` | Bus ID and processor events | Replace the complete [processor schedule](processors.md#rust-authoring-and-playback). |
| `VoiceSchedule` | Bus ID, events and balance points | Replace the schedule with per-voice pan. Supply strictly increasing frame positions and values from −1 to 1. |

### Playback rate

For a half-speed hit, use `source: Source::Varispeed { media: 8, speed: 0.5 }`
in Rust. `Source::Media(8)` means unit speed. Existing hit literals still work. Rust callers
matching every `Source` variant must handle `Varispeed` too.

Every finite signed f64 speed is valid. Pitch follows speed. Negative speed
plays backward from the offset, and zero holds that frame. This is varispeed
with linear interpolation. It can alias and does not preserve pitch when
changing duration. The half-open project span stays fixed. Set `stop`
explicitly to change how long the hit sounds. Start, stop and fades use
session frames. Offset counts whole source frames. For an absolute
project frame inside the hit, the [Batch sample](format.md) position is

```text
offset + (frame - start) * source_rate * speed / session_rate
```

Both engines snap positions within four floating-point spacings of either
endpoint, using the spacing at the larger of offset and source length.
Outside the first and last sample centers the contribution is zero. A
seek or move computes phase directly from the current hit age. Resampled
hits interpolate and apply the linear fade and level in f64 before rounding
to f32. Hit levels are still f32. Same-rate unity playback and native voices
retain the original f32 gain and fade arithmetic.

### Levels and inserts

For unity playback set both levels to one and offsets and fades to zero.
Hit fades are linear with inclusive endpoints, each zero or at least two
frames, and must fit without overlap. The delay's final fade is clamped to
its end frame. Zero disables it and one silences just the final frame.
Longer delay fades run from unity to zero, inclusive.
A ramp of N frames reaches its target on the Nth
processed sample. An interrupted trim starts from the last actual value.
Consecutive commands at the same boundary have no intervening ticks.
Upstream sums use f64 before conversion to f32. Process buses in reverse
insertion order. Use parent buses for chains. State continues even while
an input is silent or a downstream level is zero. A bus's insert changes
only on explicit replacement or bypass. Routing is append-only. General
rewiring or removal of a bus requires a new schedule.

Rust callers can implement a seekable `Voice` for each opaque event, with
all parameters, identities and dependencies resolved by their host.
`Source::Voice(Arc<dyn Voice>)` receives age = position − start + offset.
Include any release in the scheduled duration. Stateful processors implement
`Effect` with `tick` and a bounded logical `reset`. Return a stable optional
`Controls` interface to expose named parameters. Name discovery runs during
submission. Only integer slots reach the render thread. `Patch::new` and
`Delay::new` are ready-made inserts. Patch sets follow Live semantics until
the next automation point or reset. A pending set can override the first
tick after a discontinuity.

These are trusted native extensions. Keep samples deterministic and bound all
render-time work, including reset and set. No allocation, locks, file access,
panics or foreign runtime calls. A caller can prepare new kernels and compile
patches on another thread before submission. The host is responsible for
verifying equivalence, trust and CPU cost. No automatic interpretation of
external plugin code occurs. Use the [monitor worker](monitor.md)
for eligible isolated effects on the recording transport.

### Meters

`Edit::Meter { id }` meters a bus, like a DAW mixer's peak meter, from
the block where its revision applies until the session closes.
`peaks()` returns each metered bus's peak since the previous call: the
largest absolute sample on each side of what the bus passes on, after
its insert and level, as linear gain. Reading starts each peak over at
zero. Measuring only reads the output, so a metered session plays the
same samples as one without meters. An unmetered bus is never measured.

The renderer keeps each peak in its bus and hands it on after every
block. Manual and paced output publish it at once. Device output holds
it until the device has consumed the block, as it does `status`, so a
meter never shows the queued lead. Consecutive blocks share a slot
until it covers 512 frames, so a device meter can trail the sound by up
to 512 frames and a block. Audio that Stop silenced never reaches the
meters. The handoff is one pair of atomics per possible bus, allocated
with the session, and at most one `fetch_max` per metered bus and
block. The reader swaps each to zero.
The audio threads take no lock, allocate nothing and make no system
call for meters. An `audition` plays outside the buses, so it reads
zero.

## Output, positioning and cancellation

* Manual output advances on `pull(frames)` only, split into chunks of at most
  block frames. A pull is limited to 16,777,216 frames. The caller can service
  pages synchronously before each chunk.
* Paced output owns a separate worker, with the same block renderer and an
  absolute wall-clock schedule. Drain `capture()` regularly. It returns the
  oldest queued stereo frames, including stopped silence. Four seconds fit at
  the session rate, with a minimum of one block. If a whole block will not
  fit, it is dropped from capture
  and counted in `capture_dropped`. Playback still advances. Other outputs
  return an empty capture.
* Device output requires the devices feature and matching `philoop-output`
  beside the executable, or set `PHILOOP_OUTPUT` to its trusted path. When a
  `bin` folder beside the executable holds Philoop helpers, or a Mac app's
  `Contents/Helpers` does, the helper must be there instead. Only this output opens the default
  stereo device. CPAL runs in a separate process. A bounded shared-memory
  ring carries PCM and per-frame epochs. The callback reads atomic words and
  copies or converts samples. It never runs the graph, calls plugins, waits on
  pipes or takes a lock. The first callback measures the complete request,
  including all fragments of an integer conversion. Startup callbacks are
  silent and outside the output clock until a measured request fits in the
  queued audio. After arming, a shortage plays silence for that request and
  keeps the queued audio for the next one, so nothing rendered is lost or
  repeated. The producer counts each shortage in `misses` and its silent
  frames in `gaps` and keeps playing, as a DAW does after an overload.
  The producer targets the largest request observed plus about two blocks.
  While a route plays it keeps at least 40 ms queued, like a DAW's playback
  buffer, so edits, seeks and level changes are heard about 40 ms later.
  Stopped output keeps only the request margin, so Play stays prompt. Stop
  silences queued audio at once. All targets are bounded by a 16,384-frame
  ring. The initial request must fit in the
  whole blocks that fit in this ring. On later refills a partial block
  can cross the ring boundary. Its remaining samples keep the original
  epoch and its status is published at block end. The ring starts with at
  least 2048 frames of clocked silence. Normal edits cannot replace queued PCM.
  Status advances through completed consumed blocks. A request larger than
  the ring can never be served and still latches an underrun failure.
  Both audio threads request real-time scheduling: the producer through
  `audio_thread_priority` (MMCSS on Windows, time-constraint threads on
  macOS) and the helper's device thread through CPAL. `realtime` reports
  whether the producer was promoted and the device thread reported no
  refusal. A refusal keeps normal scheduling and playback continues. This
  build has no D-Bus access to RTKit, so on Linux both threads keep normal
  scheduling and `realtime` is `false`. Device buffering and speaker latency
  need hardware tests.

Use `play(epoch, visits, repeat)` or Rust
`play_from(epoch, visits, repeat, visit, frame)` for Play, seek or complete
route replacement. The starting
frame must lie inside that visit. `set_repeat` changes wrapping in place.
`audition(epoch, hit)` plays one dry interval in place of the route, honoring
level, offset, speed and fades but ignoring the bus. Resume with a new Play.
These direct Play and seek calls start cold. At every visit boundary, including a wrap,
history continues if the next start equals the preceding exclusive end.
Other jumps between visits reset effects, including oscillator phase and
delay lines. Repeat is different. Like FL Studio, where plugins do not
reset on transport, the loop point keeps effects ringing into the next
pass. `Effect::relocate` lets an insert follow its automation from the new
frame. A scheduled instrument ends a note held over the loop point, like a
note-off, and lets it release at its pitch, level and pan until the voice
plays again. If a note also sounds where the loop starts over, a voice
that was still holding starts fresh so that note strikes again. A hit whose
note ended by the loop point, as `Hit::release` counts it, finishes its
release over the next pass. A voice still holding its note fades out over
5 ms, unless it also sounds where the loop starts over. Other hits stop
there. So do streamed files, whose pages follow the playhead. A pass that ended at the loop point keeps
its delay lines in the next one, so compare a repeat with a render of the
passes played in a row rather than with the first pass.
There is no implicit pre-roll. Extend the route to include a tail. A moved
hit supplies its current age if already sounding and never emits its replaced
future attack. Audio already rendered cannot be recalled. Local edits do not
crossfade or restart other signals.

Use `play_song_from(epoch, [end, until], repeat, frame, context)` to play a
whole song as one visit from zero to `until`. With repeat it starts over at
`end`, unless the start or the playhead is already past it. Without repeat
it plays on through the tail and the silence after `end`, like the
arrangement of most DAWs. `set_wrap(epoch, end)` moves that end while the
song plays, for example after an edit makes the song longer or shorter.
Other routes ignore it. `play_out(epoch, visits, frame)` plays the visits
once and then lets the tails ring out with nothing new starting, like the
remainder a DAW renders after a passage. From its end, which `ended_at`
reports, the hits that pass the loop-point rules above play on, instruments
get `Effect::ring_out` as a note-off and stop reading their schedules, and
effects hold the last frame's automation while their history decays. The
playhead keeps counting until Stop. A context start beyond `WARM_SECONDS` reports an
error, so callers start later positions cold.

### Selections with prior DSP history

Use Rust `play_context_from(epoch, visits, repeat, visit, frame)` to hear
a selection as part of the song. For example, after a note ends at frame
15,472, call `s.play_context_from(epoch, vec![[15472, 16720]], true, 0, 15472)?`
to hear the next 1,248 frames including its release. Each later pass
carries on from the end of the one before. This is an explicit
alternative to a cold seek. It needs the same authorized, prepared session.

* Check the expected score revision on the session owner and capture a Stop
  epoch at request time. Run the method there, off the UI and audio threads.
  It takes exclusive writer access while preparing. On superseding intent
  (including edits during preparation), signal the independent Stop before
  queuing the next command. Reject stale queued requests. Preparation checks
  the epoch between 128-frame chunks, stream reads and insert builds. The
  publication and renderer fences also check it. An in-flight file read,
  effect call or device buffer can take time to finish.
* The writer advances independent instances with the same routing, timeline,
  automation and per-frame mixing as normal playback. It saves state at
  the requested frame and discontinuous visit destinations. It reads only
  the required prefix, possibly from a cached checkpoint of this revision.
  Streamed WAVs share immutable storage with private read heads. It retains
  no rendered selection audio. The existing render worker restores state at
  jumps between visits and keeps it at the loop point. Contiguous visits
  continue normally. The device callback
  continues to consume PCM. Manual playback remains deterministic.
* Preparation errors include the failing frame for signal faults. Errors
  publish no replacement start. A first start far into a song can take
  seconds. A repeated start in the same revision can reuse state. Any
  successful revision invalidates the writer cache. Keep the previous
  revision available until adoption succeeds.
* For a contextual loop, `submit` prepares new state for future visits
  when an insert or schedule changes, or a hit starts before a later
  entry point in either the old or new score. The current visit continues
  with its running history, and so does the next pass after the loop
  point. The next jump between visits uses the revised prefix.
  Level changes alone skip this preparation. An incompatible layout can
  require a new session. See [score playback](../../music/docs/native.md#in-context-playback).
* A contextual start settles earlier bus ramps to their
  committed targets once. Later changes still ramp across visit boundaries.
  Preparation uses committed target levels, scheduled events
  and the patch's declared automation. It cannot reconstruct earlier live
  gestures, transient control overrides or in-progress fader ramps.
* Supported inserts are [scheduled processors](processors.md), `Delay` and
  `Patch`. Trusted stateless effects can implement `clone_stateless` to
  provide an equivalent independent instance. Custom stateful effects cannot
  supply history yet. A nonzero contextual start fails explicitly in that
  case. Effect objects are owned, static and downcastable via Rust `Any`.
* For stateful routes the limits are 30 minutes of prefix, 128 distinct
  nonzero entry points, 12 MiB of estimated state per point and 64 MiB
  total snapshot storage including caches and pending routes. After a
  natural end or a consumed Stop the renderer returns the route's history
  through a bounded queue. The writer reclaims it before admitting further
  work. Unchanged revisions can still reuse cached checkpoints. Patch
  templates have a separate 64 MiB allowance. Temporary preparation also
  needs private stream pages and one additional working instance per insert.
  It shares immutable modules and lane data. Large state or frequent short
  jumps can consume substantial memory bandwidth. Check timing at the
  intended loop length before using a device.

Run `cargo test --locked --test context`
for device-free patch, delay, streaming, cancellation and cold-compatibility
checks. The [optional typed tests](processors.md#verification) compare
post-release and sustained windows with full-song slices, check paced
capture and report cold and cached start latency 30 seconds into four voices.

Call `stop.stop()`. It increments the epoch
independently of the queue and writer. The next writable block is silent.
On hardware the receiver also rejects previously rendered PCM with an old
epoch. An already executing callback or a device-owned buffer cannot be
revoked. A stale queued start cannot revive playback or move the reported
playhead. Device feedback keeps the last consumed transport position and
start time across the fence until a fresh start reaches the sink. Clock
and edit acknowledgments still advance while stopped.
Only a new start with the current epoch can sound. Capture the
token when the caller requests Play, before any slow preparation.

`clock` counts completed output frames monotonically, including stopped
silence. `position` is the next project frame, `visit` is zero-based and
`iteration` counts completed wraps since start. `starting` distinguishes a
pending Play from `playing`. `applied_at` and `started_at` are output frames.
A failure silences output and requires reopening. Inspect `failed`, `fault`,
`fault_at` and `gaps`. Missing pages, non-finite signals, impossible device
requests and lost workers are distinct. A device dropout is not a failure:
`failed` and `fault` stay clear while `misses` and `gaps` grow. Compare
monitor output with a fresh render only when both are zero. A failed block
counts its unwritten tail as a gap. Worker loss reports the last known clock. No missing page is
treated as valid silence. Events, bus inputs and bus outputs must all be
finite even when a later processor discards its input.

## Admission and ownership

The scheduling owner maintains a hit ID map and a persistent AVL index of start
and end edges. Updates copy affected paths. Subtree endpoint sums give the
exact peak overlap and maximum end times bound lookup. The renderer traverses
only candidate paths for the current position. A trim needs no event scan.
A pair of 128-entry single-producer rings moves prepared commands in and
displaced ownership out. Each accepted command reserves retirement capacity.
The scheduler reclaims old trees, processors, visit lists and page leases on
its next submission or at teardown. A busy queue rejects work. Stop has
no queue dependency.

At most 256 buses, 1024 bus changes per revision, 1,000,000 hits, 512
overlapping hits, 65,536 visits, 4096 media IDs and 1 through 4096 frames
per block. Delays allow 64 taps up to 4,194,304 frames. These are structural
limits. Measure the actual CPU load before deployment.
Session rate is 1 through 384,000 Hz. Choose
a realistic period for paced and device outputs.

Register each source once. `wav(id, path)` returns the source frame count.
Mono duplicates to stereo. Mono and stereo WAVs may use any positive WAV
sample rate. PCM arrays use the session rate. Use `media_duration(id)` for
a whole-file audition at speed 1 and offset 0. It returns the file duration
in session frames rounded up, including any fractional tail beyond the
last source sample. The output device must still support the session rate.
The shared RIFF reader accepts integer PCM at 8, 16, 24 and 32 bits and
IEEE float at 32 and 64 bits, including extensible headers. Playback uses
the same conversion to finite f32 as Batch. Non-finite input or a value
that overflows f32 rejects the registration without binding the ID.
Beyond EOF an interval contributes zero until its scheduled end, with
effect tails and other signals still ticking. Reading fails on truncated
or invalid files. PCM and small WAVs share 33,554,432 stereo frames of
resident capacity. Files over 262,144 frames or exceeding remaining
resident space decode once to private temporary stereo float storage.
Keep enough disk space for eight bytes per frame. Original paths are no
longer needed after admission. IDs stay bound until session teardown.

Allow up to 128 spooled files and 128 scheduled streamed intervals, with
at most 256 read heads including unretired changes. Each head uses lazily
allocated pages of 4096 frames. Direct and held reads use source pages.
For other rates a page covers 4096 consecutive in-range project ticks
and stores only the two original stereo neighbours for each tick, up to
64 KiB. Sparse reads split into bounded windows. The page worker never
interpolates or mixes audio. Extremely large strides can still cost a
seek per tick. Prime the destination page and its successor
for each visit entry into a hit and the current seek or edit point.
A hold needs just its source page. The
limit is eight distinct pages for these pairs per interval per route.
Before the first clocked callback the device lead is unknown. Prepare
up to one initial ring fill for each entry. After startup, pin any further
pages reachable in one refill of the observed lead, including the
final block's retained tail. Each cursor has
space for 48 pinned pages including pending changes and seven rolling
pages. Rapid seeks can exhaust pending lease capacity.

The writer prepares changed read heads at the next writable project frame.
This accounts for queued PCM, the block being rendered, visit boundaries
and a pending seek. The consumed position remains separate. A single atomic
operation publishes only against the same render boundary used to prepare
the pages. If rendering advanced during preparation the writer retries at
the new position. After 16 lost races or 20 ms waiting for an open boundary
it rejects the revision. These bounds exclude the time spent reading pages.
The caller can retry with the same base. The renderer never waits for I/O
or publication. Replaced page leases survive until command retirement.

The device producer checks the next block against the active page leases
and completed rolling reads. It updates sequential demand when requests
grow. If a refill reaches pages still in flight, it leaves that block
writable, without advancing clocks or DSP. New edits, seeks and Stop can
take effect at that same boundary. The receiver still counts a dropout
if it exhausts queued audio. A page service failure still surfaces on
the first unavailable sample. No disk operation runs on either audio path.

Admission fails explicitly before installation. Moving a streamed hit
within the same source reuses its cursor when the page mapping is
unchanged. Changing the speed, or the offset of a resampled hit, can
require a new cursor. Page service follows actual
read positions on a separate thread. A disk stall beyond the lookahead
plays silence until the pages arrive, counted as dropouts. Registration, seek preparation and streamed
edits can wait on the scheduling caller. Neither Stop nor the sink waits.

### Legacy 24-in-32 WAV

The default for extensible PCM with 24 valid bits in a 32-bit container
is left alignment. Batch, Plan, Playback and `audio.read` use the high 24
bits. Reads reject nonzero low padding. Ordinary packed PCM24 and full
PCM32 are unaffected.

Hound 3.5.1 can write a different layout with `WavSpecEx` set to 24 bits
and four bytes per sample. It stores the signed sample in the **low**
24 bits with a zero high byte. Earlier Hound-based playback interpreted
these files differently from Batch. A header check with
`audio.info(path).get("pcm24_in_32", False)` or Rust
`philoop_engine::is_pcm24_in_32(path)?` identifies the container layout only.
If both padding bytes are zero, the bytes alone cannot determine which
writer produced them. For instance, little-endian `00 00 c0 00` means
+0.005859375 under the standard and −0.5 under Hound. Do not infer
the packing from peak levels, file names or a successful decode.

For a **known** right-justified Hound source, make a new packed PCM24 copy
before importing it. Point a new project revision or playback registration
at that copy. Keep the source and existing archived revisions intact.


Rust offers `philoop_engine::convert_hound_24_in_32(source, destination)?`
with two path references. The converter checks the header and high padding,
sign-extends each sample and writes in bounded chunks. It preserves sample
values, channel order and rate. Ancillary metadata is omitted. An existing
destination or inconsistent padding fails the conversion. For uncertain
provenance, check against the original writer or a known-good reference
before choosing a packing.

## Measuring the sink

`Session::timing()` and `Playback.timing()` return cumulative counters for
paced output, all zero for Manual and Device. The snapshot is independent
of `status()` and may differ by a block during concurrent playback.
`blocks` counts all blocks. `active_blocks` counts blocks playing before
or after rendering, including a start and finish in the same block. Other
statistics use only active blocks.

| Field | Measurement |
| --- | --- |
| max_wake_late_ns, max_wake_gap_ns | Largest wall-clock lateness relative to intended start, and largest gap from the previous actual wake |
| process_ns, max_process_ns | Total and peak elapsed time through engine rendering, including command application |
| capture_ns, max_capture_ns | Total and peak elapsed time through the capture ring push |
| missed_before, missed_process, missed_capture | First boundary strictly past deadline, respectively wake, end of processing, end of capture |
| over_budget | Processing itself took longer than one full period |
| streaks, longest_streak | Number and maximum length of consecutive missed runs |

The absolute deadline advances by exactly one block period each time.
A late wake spanning multiple periods can count multiple missed blocks
while catching up. The three exclusive miss counters sum to `misses`
at the same completed block. Elapsed times include thread preemption.
A paced miss need not lose capture samples. These measurements do not
measure hardware latency or distinguish CPU time from OS scheduling.

Run device-free checks from `audio/`.

```sh
cargo test --locked
cargo test --locked --no-default-features --target-dir ../target/file-only
cargo test --release --locked --test playback -- --include-ignored --nocapture --test-threads=1
cargo run --release --locked --example session_latency
cargo test --locked --test context
```

The latency example schedules two independent signals and 1k, 10k or 50k
events beyond the played route. It times moving one of those events on the
writer, observes a 64-frame stereo trim and its next
adjustment through captured PCM, checks every independent sample and repeats
Stop and Play 100 times per size. Observations include control polling.

### Measurements

A Windows x64 release run at 48 kHz and 128 frames with the timing counters
enabled gave the following milliseconds. The three PCM columns cover
100 observations each. Move time measures submission only. The moved hit
never sounds in this example.

| Future events | Cold preparation | First Play | Move submit p95 | Trim PCM p95 / max | Next PCM p95 / max | Stop PCM p99 / max |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 0.59 | 3.05 | 0.014 | 3.06 / 3.12 | 2.97 / 3.12 | 3.38 / 3.39 |
| 10,000 | 4.75 | 0.94 | 0.014 | 3.08 / 3.10 | 3.08 / 3.12 | 3.11 / 3.12 |
| 50,000 | 28.83 | 1.36 | 0.017 | 3.07 / 3.55 | 3.04 / 3.15 | 3.29 / 3.38 |

Across 4425 active blocks, peak processing time was 0.0582 ms and peak
capture time was 0.0102 ms. That run had zero active misses, gaps and
capture drops. The separate
86-stream test decoded distinct synthetic files, started them together,
wrapped after 48,000 frames and compared captured samples to the exact
sum. One run counted two missed deadlines. A second counted zero, with
0.358 ms peak render plus capture time. A later instrumented run had
zero misses and 0.675 ms peak processing time. All three preserved samples.

After the render-position and WAV reader changes, repeating the paced
example at the same three sizes gave trim p95 of 3.09, 3.57 and 3.13 ms,
next adjustment p95 of 3.10, 2.89 and 2.99 ms and Stop p99 of 3.43, 3.36
and 4.17 ms. The worst observations across sizes were 6.06, 4.18 and
4.20 ms respectively. Out-of-route move submission p95 was 0.0145,
0.0168 and 0.0182 ms. Across 4440 active blocks, peak processing took
0.492 ms. The separate 86-stream check peaked at 0.319 ms. Both checks
had zero missed deadlines, capture drops or gaps.

The device protocol tests gate a synthetic child one callback at a time.
With 4096-frame blocks and three blocks queued, moving an active WAV at
consumed position 54096 first changes output frame 24576, which needs
source frame 66384. Previously this latched a missing page with 4096 gaps.
The test checks every sample across the move, seek and Stop. It also
checks 128-frame rendering with 480-frame requests, a canceled start,
large initial float and split requests, deliberate shortages that resume
without losing queued audio, the 40 ms playing lead, an impossible
request and reporting of real-time scheduling.
With source offset 4095, a 12,288-frame first request previously exceeded
the startup pins at clock 6145. Tests hold the page service while checking
both orderings of Play and measurement, a growing request, cancellation,
replacement of a waiting edit and repeated near-capacity requests.
These functional checks and short paced runs do not establish sustained
reliability under contention.
Physical devices and loopback remain unverified.

In a separate six-case desktop comparison at the same rate and block size,
both baselines were clean. A full arrangement ran for 13,334 active blocks
per case, with and without continuous pan edits and with zero or two CPU
loads. Unloaded pan crossed one deadline during rendering. Loaded idle
woke past one deadline. Both were isolated. The other two cases were
clean. The largest measured wake gap was 5.3824 ms, lateness 2.715789 ms,
engine time 1.8468 ms and capture time 0.1825 ms. No processing interval
exceeded one period, no deadline was first crossed during capture and
the comparison found no missing blocks or reference mismatches.

Earlier runs with only aggregate counters reported 461 and 748 misses
in different desktop workloads. A longer loaded drag reported ten.
Those counts alone cannot distinguish scheduling, preemption, rendering
cost or catch-up. No cause has been established for them. Use the stage
counters alongside PCM checks and preserve the original deadline.
