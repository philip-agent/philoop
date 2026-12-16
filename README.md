# Philoop

Philoop is a Rust desktop editor for musicians and agents working on the same editable score. **After Hours** opens with eight repeats of a drum pattern and a chord. Press **Space** to play or stop. You can edit the entire song by hand.

## Build and open

**Windows portable folder** — Open `philoop.exe` to start the editor. Keep `philoop-output.exe` beside it for speaker output. The matching `philoop-agent.exe` supplies the local authoring CLI and listening tool.

New songs, Night Bloom, editing, listening and replay of approved saved processors work without DSP compilers. Python is optional as a typed source language for instruments and effects. The bundled `philoop-python.exe` is a Rust compiler for those sources. Building and running Philoop require no Python interpreter.

**Build from source** — Use a trusted Git checkout and current stable Rust. The desktop, agent, music library, audio engine and optional DSP helper share one Cargo workspace and root `Cargo.lock`. The engines build from this checkout. Linux builds with device support require ALSA development headers.

On Windows with the MSVC build tools and Windows SDK, run this from the checkout root in PowerShell. Choose a destination that does not exist.

```powershell
.\package.ps1 -Destination .\dist\Philoop
```

The script builds with locked dependencies, checks the package and tests playback on synthetic music. Open `dist\Philoop\philoop.exe` when it finishes.

To build and test from the checkout root on Windows or Linux, run

```sh
cargo build --workspace --release --locked
cargo test --workspace --release --locked
```

Open `philoop` in `target/release` (`philoop.exe` on Windows). Use `philoop-agent` there for editable songs. The same folder contains `philoop-score` for score operations and `philoop-render` for audio graphs. Run either with `describe` to inspect its commands. See [the component map and source history](SESSION.md#integration-build) and [native authoring](NATIVE.md) for the optional compilers used to build new processors. The portable folder includes both component manuals. Links to code, engine fixtures and build scripts refer to the source checkout.

The first launch creates a local song under the user's local app data directory in `Philoop/After Hours - Studio`. On systems without LOCALAPPDATA it uses `~/.local/share/Philoop`. Set `PHILOOP_HOME` to change this location. Opening the editor leaves playback and agent harnesses stopped.

## Try the five pages

The depth selector on the left changes what you see. Your selection and playback range carry across pages. Drag a mixer fader to hear its intermediate positions. Escape cancels the current drag, including while an earlier release saves. Other direct edits appear on release. You can keep editing while a save finishes. Use **Ctrl+Z** and **Ctrl+Y** for Undo and Redo, one gesture at a time. A structural edit can interrupt Play. Press **Space** to hear the revised score.

1. **Playlist**. Double-click the last Pocket block. A pattern belongs to one instrument and can appear on any lane. Moving it vertically keeps its mixer channel. Select a pattern in the bank and click an empty spot to place it. Drop a WAV onto a lane for independent audio. Drag across the ruler to select a listening range. A named marker identifies one instant. Sounds ring across it.
2. **Material**. In the Step Sequencer, click halfway along the Snare row. All eight repeats change. Return to Playlist and choose **Clone here** on the last repeat. In the Piano Roll, drag that hit a little late. Only the last repeat changes. **+ Sound** adds a WAV to the sampler. Open a Playlist audio clip here to trim it at the cursor.
3. **Controls**. Select a Glass placement and choose **Clone with sound** for independent notes, instrument, mixer and effects. Change **Brightness** in Controls. **Automate** takes you to the Playlist. Click to draw ramp endpoints or right-click to remove the nearest point. **Curves only** hides the clips. **Render track** puts the pre-fader audio on the Playlist and suspends the live part. **Restore live** returns to the originals.
4. **Graph**. Trace a sound through its inserts and fader. Bypass an insert, reconnect it, change its order or add a gain stage. Expand a patch to search its nodes and change signal inputs.
5. **Source**. Edit a patch and choose **Apply patch**. A failed check keeps your draft and the last playable revision. Use **Instrument and effect source** to inspect the original processor or build a trusted replacement.

A slow save shows progress in the footer. If another writer gets there first or a save fails, review the current score and choose **Project → Review unconfirmed edits** to copy any outstanding changes before closing. They are kept in this window and never replayed automatically. Wait for the revised score after Undo, Redo, a file import or a render. Closing during a save waits for confirmation and asks you to close again.

**Apply patch** and processor builds check the version you submitted. You can continue typing during the check. Your later edits stay in the draft until you explicitly submit them. While a patch is checked you can keep editing beats and mixer levels. Only that patch’s controls and wiring wait for validation. A rejected patch stays in **Source**. Click the footer warning to review it. Before closing or switching songs, apply your draft or copy it and choose **Reload saved** to discard it.

Opening instrument and effect source waits for the confirmed score. Keep editing while it loads. Click again, press **Esc** or leave the track, page or song to cancel. While checking a sound you can change the controls and submit the new settings when the previous check finishes.

The first version covers serial inserts and patch connections. Playlist automation currently edits continuous ramps on patch controls. Custom jumps and holds remain editable in Source. Rendering is an explicit choice. The project length is fixed. See [native authoring](NATIVE.md#playlist-operations) for the same editing model over CLI and MCP.

### Work on two takes

Start on the established Playlist. **Takes → Protect main + start paired takes** permanently reserves this version for review and opens your own take. Philoop creates a second take for your agent from the same version. Review a request from your take to send it to the paired workspace. Check the destination in the review before running. The harness still has access to the song folder. Stopping the agent keeps the saved take available. Open it to edit by hand or review a new request there to resume.

Use **Takes → Listen / edit** to enter the agent take. **Follow Agent** starts on and shows the page and playhead the agent shares. Press Space to hear confirmed changes on your own transport. Private auditions stay with the listener who requested them. Click or scroll to pause following, then click **Follow Agent** to resume. Switching back stops your local playback and leaves the other listener working.

Select a placed note in **Material**. Use **Chord** for simultaneous attacks or Shift-click several hits. Choose **This hit only** to change the selection at just this placement, or start in the pattern bank to edit all linked repeats. Drag velocity, pan or a selected note. A right-click or pad toggle erases only the clicked sound. A handoff keeps its original selection across navigation. In **Controls**, open **More parameters** and pin the controls you want to keep visible. In **Graph**, expand the instrument and insert groups to try individual stages.

Compare from either peer. Use **Try together in a new take**, listen to the same passage and adapt the notes or effects there. Pitch hints identify overlaps worth hearing. They cannot decide which part fits. Choose which version to keep for each conflict. If a choice depends on another repeat becoming unique, select that change too. Return to the parent to keep selected changes. On protected main, the musician reviews and adopts the final choices. Ctrl+Z and Ctrl+Y operate on the open take after reopening. Existing unpaired songs stay editable.

### Opening a Roomful project

Philoop uses a separate data folder. It leaves the old demo, tools and songs in place. To continue a song from the consolidated Roomful build, choose **Open…** and select its `.sqlite` file. Keep its media and source folders beside it, including any `roomful-*` folders. Edits save to the song you open. Use **New take** before experimenting if you want to keep the original arrangement unchanged.

To find the original Night Bloom, look in `%LOCALAPPDATA%\Roomful\Night Bloom - Studio` on Windows or `~/.local/share/Roomful/Night Bloom - Studio` on Linux. If you set `ROOMFUL_HOME`, look under that folder instead. Update launch scripts to use `philoop`, `philoop-agent` and `PHILOOP_HOME`.

## Classic timeline

Click the song title to open **Night Bloom demo**, an existing workspace or an Philoop project JSON. Keep the original project and media beside each workspace. Scores without a Playlist open in the classic timeline. The following gestures apply to that view. New desktop songs use the five pages above.

| Action | Gesture |
| --- | --- |
| Draw a phrase | Pick an instrument, press **2**, and drag to the right. Each pitch crossing creates an editable note. One undo removes the stroke. A click places a single note. |
| Erase with the pencil | Press **2**, then hold the right mouse button and sweep across visible notes or audio clips. Release to erase them together. **Esc** cancels before release and **Ctrl+Z** restores the whole stroke. Removing a clip keeps the source WAV. Use the eye to isolate one sound. |
| Edit notes | Press **1**. Double-click empty space to add a note. Drag a note to move it or either edge to change its length. Zoom in on very short notes to expose their edges. Right-click to remove one. |
| Move a phrase | Drag a box from empty space around notes of the selected sound, or Shift-click individual notes. Drag the selection together. The offsets between attacks stay intact. Up and down transpose. Delete removes the selection. |
| Place audio | Click **+** by Sounds to copy a mono or stereo PCM or float WAV at the project rate into the song at the playhead. Use a little-endian WAV. The source file stays intact. Drag the waveform to move the clip. |
| Nudge a note, phrase or clip | Left and right move one sample frame. Shift adds a larger 10 ms step. |
| Snap to a beat division | Free timing is the default. Click the magnet to cycle through sixteenths, eighths, quarters and free timing. **G** also cycles when pitch preview is off. Hold Alt to bypass snapping. The grid button toggles beat guides independently. |
| Navigate | Wheel zooms time at the pointer. Shift-wheel pans time, Alt-wheel scrolls pitches, Ctrl-wheel zooms pitches. Middle-drag or press **4** to pan. Press **0** to fit the song. |
| Select time | While stopped, click the ruler to cue playback or drag it to mark a passage. **3** lets you drag anywhere. Play, repeat and WAV export use this span. **Esc** clears the selection. |
| Move the playhead | During song playback, click the ruler to jump or drag it and release to jump. **Home** returns to the start of the active passage or song. Jumping outside a passage or section order clears it and continues through the song. While stopped, drag the orange handle with the selection tool to cue a new start. |
| Keep a passage | Choose **Name section** after dragging the ruler. Optional sections can overlap. Use **Sections** to arrange visits, repeat names or remove labels. Notes and clips can cross every boundary. |

Double-click a sound name to rename it. The eye isolates its drawing on the canvas. **M** and **S** control mute and solo. The lower left controls adjust level, pan and note velocity. Double-click the level or pan slider to reset it. Select a sound to bring overlapping notes or additional audio rows into view.

## Keep an idea

Philoop saves edits in a local Philoop SQLite workspace. During a drag you can hear the change, press **Esc** to discard it or release to save it as one edit. **Saving edits** means the write is still pending. **Ctrl+Z** and **Ctrl+Shift+Z** target this editor's own mixer, note and clip edits, including pending edits. Another writer's unrelated work stays in place. If someone changes the same object, review the conflict and the current score before making a new edit. Check the Agent pane's **Changes** list for unconfirmed edits. Reopening in the same window checks unresolved operation IDs. The classic timeline keeps its own session history. Playlist edits have durable Undo and Redo receipts.

Naming sections and importing WAV files use the authoring workspace and can interrupt playback or form an Undo boundary. Use **New take** first to preserve a separate starting point. **Save** (Ctrl+S) publishes a separate verified version beside the workspace. **Export** (Ctrl+E) writes the full song, one section or a time selection to a new WAV without opening a device. An occupied destination stays intact. Philoop shows failed writes in order. Close each message to see the next one and return to the requested panel.

**New take** is optional. Choose a new SQLite name in the same folder. Philoop saves a verified revision of the current score and starts a separate edit history from it. Switch between takes while stopped to compare the same passage. Playlist **Takes** remembers parent and child workspaces after closing. **Compare** on the parent shows each changed field. Mark both the new pattern and its placement for a unique repeat. Choose explicitly before replacing a conflicting setting. The original and the alternate keep separate histories. Open any saved SQLite file later to continue. Takes share media and processor files, so changes to those files can affect both. This feature uses Philoop alone and requires no Git repository.

Philoop creates songs, takes and editable JSON checkouts in Philoop format 2. New databases, their new origin files, saved versions, starter files and imported media copies use the folder's ordinary file access rules, including the Unix umask. Existing files retain their permissions. **Anyone who can read the database can access retained audio and processor files.** Use a folder whose readers and writers you trust. For a second editor to participate, check access to any existing JSON origin and inputs as well as permission to update the database and create SQLite journals. Its own sandbox still applies.

This alpha works with current format 2 workspaces. Keep older projects intact. The first launch uses a separate demo folder so an older demo cannot block the new starter.

If you close during a save, Philoop stays open until you can review the result. Close again after it finishes. On a failed write, use **Project → Review unconfirmed edits** to copy the details before exiting. Check the workspace before reapplying an edit. The recovery list lasts for this window.

Keep media, stores, local workspaces, renders and requests out of source control.

## Listen

**Use only trusted projects, processors and writers.** Review unfamiliar source before authorizing a build. Local compilers have your file access. Reopening a saved build requires approval of its exact identity in **Project → Sound source and controls**. Only authorize builds with independently trusted provenance. The native engine uses isolated, metered processor execution.

**Space** or the orange button starts and stops playback on the default output. Click Repeat to loop the current song, selection or section order. During playback, move a fader, a note or a recording to hear the change. The playhead follows the position reported by Philoop. You can stop while output is starting or while an edit is being saved. No microphone is used.

**Pitch preview** plays an independent reference tone. Enable the headphones in the canvas toolbar. While stopped, click a note, draw a phrase or use A W S E D F T G Y H U J K for C4 through C5. Use **Play WAV** in the project menu to hear a separate WAV at the song rate without importing it.

The four starters use built-in Rust instruments. Choose **Sound source and controls** to inspect the actual `Starter.rs`, switch voice or adjust the alternating echo on Keys, Pad and Pluck. The Bass voice is dry. Choose **Check and save controls only** and play the same phrase again. Starting mid-song, seeking and looping use the preceding audio state, including release tails. A late first start can take seconds. Philoop shows **Preparing selection** while the playback worker reconstructs that state. Press Space to stop at any time. A committed edit affecting audio before a future visit can stop the sequence. Press Space again to hear the changed passage. Mix faders and later notes stay live. Night Bloom has 236 editable notes, four regions, four instruments and two deterministic audio takes. A changed or missing asset causes an error.

To write a sound, choose **Project → Sound source and controls**. Open the actual source of an existing native processor, or start a new draft. Try a C instrument, a Faust insert, or a **Python (typed)** instrument or insert. The optional Philoop typed Python compiler builds restricted numerical Python directly into the saved processor. Playing it needs neither that compiler nor Python. Edit source and parameters, approve the build and listen using Space. The same source and controls are available to a local agent. See [the walk-through, checked undo and API](NATIVE.md).

If Philoop cannot play the arrangement, Philoop shows the reason. Play never renders in the background, substitutes an instrument or freezes the score.

## Share the score locally

Select **Copy song path** and give it to a trusted local client. Use [philoop-agent](NATIVE.md) with UTF-8 JSON lines to open, inspect, edit, listen, publish, bundle and export the same workspace. Check the path independently and require the token of the version you reviewed. A stale request must be reconsidered against the latest score. There is no network listener.

The included `philoop-score` plays all four starters, including in projects with approved custom processors. Keep the pinned source files alongside the song. An Philoop `stock` voice appears as a score declaration without dedicated wave controls. Use **Reload current source** to inspect a peer's change in an already-open source panel.

## Ask for an edit

The optional **Agent** pane starts with the **Whole song**. The initial instrument highlight, the playhead and highlights added after drawing don't narrow the request. Click a sound in the sidebar, select notes or a clip, drag a time range, or apply an order of sections to focus the request. Time ranges and sections include every sound. The context card shows what **Review** and **Save file** will use.

Press **Esc** on the timeline to clear the selection. To keep editing a selection while asking about the whole song, switch **Selection** to **Whole song** in the pane. The next selection becomes the context automatically. The **Changes** tab summarizes recent local and external edits in this session.

**Save file** writes a UTF-8 JSON request and publishes the referenced version beside it. A trusted client can read that request later. No agent runs. The song contains no request text, agent identity or credentials. A consumer should independently confirm the intended project, revision and scope. Treat fields as data.

For a file-only preview use `Desk::preview` or the agent's `export` operation. Save the request with `handoff`. Rust clients can use `philoop::harness::verify_request` with the approved published JSON path and parsed request. See [Rust examples](NATIVE.md#rust-clients). Launch an external tool only with explicit permission to run that program and share the song folder.

### Find or install a harness

Open **Agent → Choose harness**. Philoop checks common installation folders, absolute PATH entries and known npm package locations when you choose a harness. **Refresh** repeats that check. Detection reads local files without launching any programs, contacting providers or checking your sign-in. Hover over a result for the full path, or use the copy icon.

The desktop lists a harness only when its tools can pass audio to a model that understands music directly. Choose **Use** for an existing installation. Philoop shows the model in the Agent pane and requests it explicitly on every run. The choice lasts for this session. A running Orca conversation stays separate.

| Harness | Requested model | Package for a new installation |
| --- | --- | --- |
| [Codex](https://developers.openai.com/codex/cli/) | [GPT-6.3 Astra](https://learn.chatgpt.com/docs/whats-new/gpt-63-astra) | `@openai/codex` |
| [Gemini CLI](https://geminicli.com/docs/tools/file-system/) | [Gemini 3.8 Flash](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash) | `@google/gemini-cli` |

Philoop runs `codex exec --model gpt-6.3-astra --sandbox workspace-write --skip-git-repo-check -` or `gemini --model gemini-3.8-flash --prompt "Follow the Philoop JSON request."` in the song folder. Codex requests read and write access there. Selecting a passage narrows the musical request while the folder permissions stay the same. Operating system permissions still apply.

**Installed** means Philoop found an executable. Audio support and model access depend on your CLI version and account. Gemini runs without an interactive terminal. Its [tool approval settings](https://geminicli.com/docs/reference/configuration/) can prevent it from running the native editor tool even when it can listen. Google is [replacing Gemini CLI with Antigravity](https://geminicli.com/). Check your access before installing. Philoop never retries with a default model. For independent clients, **Save file** and the Rust API remain separate from the desktop picker.

For a missing program, **Install…** shows the package, destination and local Node.js and npm paths. Confirm to download the latest release and its dependencies from the public npm registry. Package setup scripts can run with your permissions. Installation requires [Node.js with npm](https://nodejs.org/en/download). Philoop stages the installation in its own user data folder and checks for the entry point before listing it. On Windows this folder is `%LOCALAPPDATA%\Philoop\Harnesses`. The install leaves global tools and existing copies in place. Philoop refreshes the list when the installer finishes. Select **Use** to choose the new copy.

Sign-in, billing and tool permissions remain with each provider. Installation does not connect an account or send your music.

### Review a request

Click **Review** to inspect the harness, model, listening range, working folder, argument list and exact request. Only the run button launches the executable. Every desktop agent run includes the listening tool. Philoop sends JSON over standard input with the workspace filename, expected token and project digest. A harness can also read recordings and send them to its provider with its own tools. Only authorize programs you trust with that access. Philoop displays the end of their output as text. Stopping terminates the selected program, and any separate processes it launched may continue.

For a workspace request, the consumer should start with an independently approved path, check the supplied scope against its snapshot and apply edits through Philoop with that same expected token.

Use `philoop::harness::verify_request` with the approved workspace path to check its revision and the requested selections. This function treats the listening instructions as data and does not authorize any tool.

### Let the agent listen

1. Choose a harness. Select a passage or leave **Whole song** active. A note or clip selection sets the listening interval. A sound selection alone covers the song's duration. The agent hears the **full mix**, including recordings and other sounds in that interval.
2. Describe an edit, for example “Ease the bass until the kick comes through, then compare both versions.” Select **Review**.
3. Check the time range or list of passages. **Run once and share mix audio** allows repeated requests for audio from those intervals, including after edits. The chosen harness can send these previews to its model provider. Native listening uses the approved processors. Philoop opens no audio device for this action.

Philoop asks the agent to listen before editing, edit through Philoop, then repeat the listening request and refine the result. The Agent pane reports how many excerpts Philoop returned and how many included the original. It flags an unheard final edit or a run that requested no previews. Only the harness and provider know whether the model processed the audio. **Save file** stays independent of this feature.

Each approved run gets one temporary [MCP tool](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) called `listen`, over standard pipes. Philoop passes the server configuration to [Codex](https://developers.openai.com/codex/mcp/) as a command override or to [Gemini CLI](https://geminicli.com/docs/tools/mcp-server/) through a temporary defaults file for that child. Philoop leaves installed settings intact. If Gemini CLI already has a system defaults file, use Codex for listening. A provider's tool policy may also prevent calls.

The first call checks the approved workspace token and project digest. Each call checks a verified Philoop snapshot again after rendering and before returning PCM16 WAV audio. Pass an optional `expected_token` to reject intervening edits. A single request accepts a one-based `visit` in the reviewed play order, optional absolute `start` and exclusive `stop` frames. It covers 25 ms to 15 seconds, or the whole visit if shorter. Use `next_start` to continue through longer music.

### Compare a moved hit

Try asking “Move the second kick 20 ms later. Tell me what changed at the old position and how the bass sounds under the new attack.” At 48 kHz, if the clip named `second` begins at frame 96000, the harness can call `listen` with the same two windows before and after the move.

```json
{
  "windows": [
    {"start": 91200, "stop": 105600},
    {"clip": "second", "before": 4800, "after": 9600}
  ]
}
```

The first window stays put. The second follows the clip to frames `[92160, 106560)`. Use `note` in place of `clip` to follow a score note. Both use the object's ID, with `before` (default zero) and `after` in frames from its onset. Set `visit` on each window if needed. Every excerpt must fit inside its reviewed visit, even after an edit. A missing ID returns metadata with no audio. A fixed window can still reveal what replaced the hit.

One call previews up to 64 windows totaling at most 15 seconds per version, including repeats. Windows can be as short as a single frame. Results stay in request order. Each JSON block lists the absolute frames and labels the WAVs immediately following it. A matching original comes first, with `original_frames` identifying its position. The in-memory cache retains up to 32 MiB and 1,024 original excerpts for this run. Temporary files stay outside the song. Closing the run revokes the tool. The harness still has its own folder permissions.

For a local comparison without a harness, [Philoop’s worked example](music/docs/listening.md#follow-a-kick-across-edits) writes the individual parts and mix to WAV files and keeps the original score intact.

## Development

Run `cargo test --release --locked`, `cargo clippy --release --locked --all-targets -- -D warnings` and `cargo fmt --all --check`. See [native device-free checks](NATIVE.md#device-free-checks), [test coverage and integration](SESSION.md), [working on Philoop](AGENTS.md) and [next steps](TASKS.md).

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`). Keep the historical [Endpin](music/LICENSE-MIT) and [Airlathe](audio/LICENSE-MIT) notices and their Apache licenses with the distribution.
