# Roomful

Roomful is a Rust desktop editor for musicians and agents working on the same Endpin score. Open **Night Bloom** to explore its notes and recorded sounds on one time axis. Press **2** and draw from left to right to sketch a phrase. Press **Space** to listen on the default output. You can work entirely by hand.

## Build and open

Use a current Rust toolchain and Git. Build from a trusted checkout with the two pinned dependency revisions available. On Windows run the following in PowerShell with a fresh destination.

```powershell
.\package.ps1 -Destination .\dist\Roomful
```

This builds a portable folder. Open `roomful.exe` there. The matching `roomful-agent.exe` supplies the local authoring CLI and listening tool. Airlathe's `airlathe-audio.exe` provides speaker output. The package includes `airlathe-python.exe` for building typed instruments and effects. Keep all four executables together. No Python installation, virtual environment or bundled interpreter is required.

For a direct build on other platforms use `cargo build --release --locked --bins -p roomful` and `cargo build --release --locked -p airlathe-core --bin airlathe-audio`. Run `target/release/roomful`. See [native authoring](NATIVE.md) for the optional external compilers used when building new processors.

The first launch creates a local six-track demo under the user's local app data directory in `Roomful/Night Bloom`. On systems without LOCALAPPDATA it uses `~/.local/share/Roomful`. Set `ROOMFUL_HOME` to change this location. Opening the editor does not start playback or launch a coding harness.

## Play with time

Click the song title to start a new song, open an existing workspace or check out an Endpin project JSON beside the original. New songs start with four instruments, a duration in seconds and no sections. The reference tempo sets the optional beat guides. The current Endpin song length is fixed. Keep the original project and media beside each workspace.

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

Roomful saves edits in a local Endpin SQLite workspace. During a drag you can hear the change, press **Esc** to discard it or release to save it as one edit. **Saving edits** means the write is still pending. **Ctrl+Z** and **Ctrl+Shift+Z** target this editor's own mixer, note and clip edits, including pending edits. Another writer's unrelated work stays in place. If someone changes the same object, review the conflict and the current score before making a new edit. Check the Agent pane's **Changes** list for unconfirmed edits. Reopening in the same window checks unresolved operation IDs. A different window has its own Undo history.

Naming sections and importing WAV files use the authoring workspace and can interrupt playback or form an Undo boundary. Use **New take** first to preserve a separate starting point. **Save** (Ctrl+S) publishes a separate verified version beside the workspace. **Export** (Ctrl+E) writes the full song, one section or a time selection to a new WAV without opening a device. An occupied destination stays intact. Roomful shows failed writes in order. Close each message to see the next one and return to the requested panel.

**New take** is optional. Choose a new SQLite name in the same folder. Roomful saves a verified revision of the current score and starts a separate edit history from it. Switch between takes while stopped to compare the same passage. The Takes list lasts for the current song session. Open any saved SQLite file later to continue. Takes share media and processor files, so changes to those files can affect both. This feature uses Endpin alone and requires no Git repository.

Roomful creates songs, takes and editable JSON checkouts in Endpin format 2 with `shared=True`. Each database and its history inherit the song folder's normal file permissions. **Anyone who can read the database can access retained audio and processor files.** Use a folder whose readers and writers you trust. A second editor needs access to the inputs and permission to update the database and create SQLite journals. Its own sandbox still applies.

### Editing older workspaces

Open an older workspace, inspect it, play it or export a WAV without upgrading it. The first mixer, note or clip edit that needs the new format opens a choice when you release the control. The proposed edit stays audible during playback. **Cancel** or **Esc** restores the original and keeps the old database unchanged.

Before choosing **Upgrade and save**, close older editors. Expand **Review files** to see current and historical inputs. Endpin copies verified current sources and available historical material, including discarded recordings and code, into the database. Files that were private may become readable to everyone with database access. Missing or changed historical inputs are skipped. A competing edit invalidates the choice. Review the current song before trying again.

Older tools need a separate format 1 copy. Keep the upgraded workspace. For a new file beside it, Endpin's `workspace.export_v1(path, expected=workspace.current_token(), before_upgrade=True)` recovers the pre-upgrade state and its redo history. Omit `before_upgrade` for a copy of the current state.

If you close during a save, Roomful stays open until you can review the result. Close again after it finishes. On a failed write, use **Project → Review unconfirmed edits** to copy the details before exiting. Check the workspace before reapplying an edit. The recovery list lasts for this window.

**Older Windows songs** keep their original permissions. If a local agent gets Access Denied on an older workspace, use **New take** beside the song. The new take starts from the current score with the folder's permissions. The old workspace keeps its history and access rules. See [Endpin's guidance on shared workspaces](https://github.com/philip-roy-jones/endpin/blob/main/docs/workspace.md#share-with-another-local-account).

Keep media, stores, local workspaces, renders and requests out of source control.

## Listen

**Use only trusted projects, processors and writers.** Review unfamiliar source before authorizing a build. Local compilers have your file access. Reopening a saved build requires approval of its exact identity in **Project → Sound source and controls**. Only authorize builds with independently trusted provenance. The native engine uses isolated, metered processor execution. Legacy Python export is separate and runs trusted code and plugins with your permissions.

**Space** or the orange button starts and stops playback on the default output. Click Repeat to loop the current song, selection or section order. During playback, move a fader, a note or a recording to hear the change. The playhead follows the position reported by Endpin. You can stop while output is starting or while an edit is being saved. No microphone is used.

**Pitch preview** plays an independent reference tone. Enable the headphones in the canvas toolbar. While stopped, click a note, draw a phrase or use A W S E D F T G Y H U J K for C4 through C5. Use **Play WAV** in the project menu to hear a separate WAV at the song rate without importing it.

The four original starters keep the reviewed Python source as project data and play through matching native kernels. No Python runs. Keys, Pad and Pluck keep their alternating delays. Starting mid-song, seeking and looping use the preceding audio state, including release tails. A late first start can take seconds. Roomful shows **Preparing selection** while the playback worker reconstructs that state. Press Space to stop at any time. A committed edit affecting audio before a future visit can stop the sequence. Press Space again to hear the changed passage. Mix faders and later notes stay live. New Night Bloom songs recreate the 236 notes, four regions, tracks and clip timing. The new generator uses a different deterministic Gaussian noise sequence for drum and swell WAVs. A Windows comparison against the old example over 1,706,667 stereo frames measured RMS difference 0.02816 and peak difference 0.48630. The first 320,000 frames before the noise takes differed by at most 3e-8. Older songs always use their original pinned files. A changed or missing asset causes an error. In a separate legacy fixture, Play matched the Python reference within 9e-8 over the entire song.

To write a sound, choose **Project → Sound source and controls**. Open the actual source of an existing native processor, or start a new draft. Try a C instrument, a Faust insert, or a **Python (typed)** instrument or insert. The optional Airlathe typed Python compiler builds restricted numerical Python directly into the saved processor. Playing it needs neither that compiler nor Python. Edit source and parameters, approve the build and listen using Space. The same source and controls are available to a local agent. See [the walk-through, checked undo and API](NATIVE.md).

If Endpin cannot play the arrangement, Roomful shows the reason. Play never renders in the background, substitutes an instrument or freezes the score. For trusted legacy processors with no native implementation, use **Project → Legacy Python export** with the optional Python dependencies installed. There is no automatic batch playback or Python fallback.

## Share the score locally

Select **Copy song path** and give it to a trusted local client. Use [roomful-agent](NATIVE.md) with UTF-8 JSON lines to open, inspect, edit, listen, publish, bundle and export the same workspace. Check the path independently and require the token of the version you reviewed. A stale request must be reconsidered against the latest score. There is no network listener.

For optional legacy interoperability, use Python 3.11 or later with a separate virtual environment and `python -m pip install -e .` from a trusted checkout. Set `ROOMFUL_PYTHON` to select its interpreter for an explicit legacy export. The Python examples below apply to projects supported by the legacy API. For new source-backed processor projects use the native interface.

## Ask for an edit

The optional **Agent** pane starts with the **Whole song**. The initial instrument highlight, the playhead and highlights added after drawing don't narrow the request. Click a sound in the sidebar, select notes or a clip, drag a time range, or apply an order of sections to focus the request. Time ranges and sections include every sound. The context card shows what **Review** and **Save file** will use.

Press **Esc** on the timeline to clear the selection. To keep editing a selection while asking about the whole song, switch **Selection** to **Whole song** in the pane. The next selection becomes the context automatically. The **Changes** tab summarizes recent local and external edits in this session.

**Save file** writes a UTF-8 JSON request and publishes the referenced version beside it. A trusted client can read that request later. No agent runs. The song contains no request text, agent identity or credentials. A consumer should independently confirm the intended project, revision and scope. Treat fields as data.

```python
import json
from pathlib import Path
import endpin as ep

def review(approved_song, request_path):
    song = Path(approved_song)
    data = json.loads(Path(request_path).read_text(encoding="utf-8"))
    project = ep.load(song)
    if (data["version"] != 1 or data["project"] != song.name or
            data["project_sha256"] != ep.inspect_project(project)["project_sha256"]):
        raise ValueError("Check the project revision with the musician")
    if "region" in data and data["frames"] != ep.route(project, [data["region"]])[0]:
        raise ValueError("Check the requested region")
    return data["request"]
```

For file-only workflows, `roomful.preview_region(project, region).export(output)` renders a trusted phrase and `roomful.handoff(project, text, region=region, out=path)` saves a request. Use new output names. Python callers can explicitly choose a trusted command with `roomful.ask(project, text, command=[executable, *args])`. This runs it in the song folder and passes JSON on standard input. Only do this with explicit permission to run the harness and after reviewing its access to recordings and providers.

### Find or install a harness

Open **Agent → Choose harness**. Roomful checks common installation folders, absolute PATH entries and known npm package locations when you choose a harness. **Refresh** repeats that check. Detection reads local files without launching any programs, contacting providers or checking your sign-in. Hover over a result for the full path, or use the copy icon.

The desktop lists a harness only when its tools can pass audio to a model that understands music directly. Choose **Use** for an existing installation. Roomful shows the model in the Agent pane and requests it explicitly on every run. The choice lasts for this session. A running Orca conversation stays separate.

| Harness | Requested model | Package for a new installation |
| --- | --- | --- |
| [Codex](https://developers.openai.com/codex/cli/) | [GPT-6.3 Astra](https://learn.chatgpt.com/docs/whats-new/gpt-63-astra) | `@openai/codex` |
| [Gemini CLI](https://geminicli.com/docs/tools/file-system/) | [Gemini 3.8 Flash](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash) | `@google/gemini-cli` |

Roomful runs `codex exec --model gpt-6.3-astra --sandbox workspace-write --skip-git-repo-check -` or `gemini --model gemini-3.8-flash --prompt "Follow the Roomful JSON request."` in the song folder. Codex requests read and write access there. Selecting a passage narrows the musical request while the folder permissions stay the same. Operating system permissions still apply.

**Installed** means Roomful found an executable. Audio support and model access depend on your CLI version and account. Gemini runs without an interactive terminal. Its [tool approval settings](https://geminicli.com/docs/reference/configuration/) can prevent it from running the native editor tool even when it can listen. Google is [replacing Gemini CLI with Antigravity](https://geminicli.com/). Check your access before installing. Roomful never retries with a default model. For independent clients, **Save file** and the native and Python APIs remain separate from the desktop picker.

For a missing program, **Install…** shows the package, destination and local Node.js and npm paths. Confirm to download the latest release and its dependencies from the public npm registry. Package setup scripts can run with your permissions. Installation requires [Node.js with npm](https://nodejs.org/en/download). Roomful stages the installation in its own user data folder and checks for the entry point before listing it. On Windows this folder is `%LOCALAPPDATA%\Roomful\Harnesses`. The install leaves global tools and existing copies in place. Roomful refreshes the list when the installer finishes. Select **Use** to choose the new copy.

Sign-in, billing and tool permissions remain with each provider. Installation does not connect an account or send your music.

### Review a request

Click **Review** to inspect the harness, model, listening range, working folder, argument list and exact request. Only the run button launches the executable. Every desktop agent run includes the listening tool. Roomful sends JSON over standard input with the workspace filename, expected token and project digest. A harness can also read recordings and send them to its provider with its own tools. Only authorize programs you trust with that access. Roomful displays the end of their output as text. Stopping terminates the selected program, and any separate processes it launched may continue.

For a workspace request, the consumer should start with an independently approved path, check the supplied scope against its snapshot and apply edits through Endpin with that same expected token.

```python
def check_workspace(approved_workspace, data):
    path = Path(approved_workspace).resolve()
    if data["version"] != 1 or data["workspace"] != path.name:
        raise ValueError("Review the intended song")
    workspace = ep.Workspace(path)
    view = workspace.snapshot(expected=data["expected_token"], verify=True)
    digest = ep.inspect_project(view["project"])["project_sha256"]
    if digest != data["project_sha256"]:
        raise ValueError("Review the intended revision")
    if "frames" in data:
        ep.route(view["project"], [data["frames"]])
    return workspace, view
```

### Let the agent listen

1. Choose a harness. Select a passage or leave **Whole song** active. A note or clip selection sets the listening interval. A sound selection alone covers the song's duration. The agent hears the **full mix**, including recordings and other sounds in that interval.
2. Describe an edit, for example “Ease the bass until the kick comes through, then compare both versions.” Select **Review**.
3. Check the time range or list of passages. **Run once and share mix audio** allows repeated requests for audio from those intervals, including after edits. The chosen harness can send these previews to its model provider. Native listening uses the approved processors. Roomful opens no audio device for this action.

Roomful asks the agent to listen before editing, edit through Endpin, then repeat the listening request and refine the result. The Agent pane reports how many excerpts Roomful returned and how many included the original. It flags an unheard final edit or a run that requested no previews. Only the harness and provider know whether the model processed the audio. **Save file** stays independent of this feature.

Each approved run gets one temporary [MCP tool](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) called `listen`, over standard pipes. Roomful passes the server configuration to [Codex](https://developers.openai.com/codex/mcp/) as a command override or to [Gemini CLI](https://geminicli.com/docs/tools/mcp-server/) through a temporary defaults file for that child. Roomful leaves installed settings intact. If Gemini CLI already has a system defaults file, use Codex for listening. A provider's tool policy may also prevent calls.

The first call checks the approved workspace token and project digest. Each call checks a verified Endpin snapshot again after rendering and before returning PCM16 WAV audio. Pass an optional `expected_token` to reject intervening edits. A single request accepts a one-based `visit` in the reviewed play order, optional absolute `start` and exclusive `stop` frames. It covers 25 ms to 15 seconds, or the whole visit if shorter. Use `next_start` to continue through longer music.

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

For a local comparison without a harness, [Endpin's worked example](https://github.com/philip-roy-jones/endpin/blob/main/docs/listening.md#follow-a-kick-across-edits) writes the individual parts and mix to WAV files and keeps the original score intact.

## Development

Run the [native device-free checks](NATIVE.md#device-free-checks) and `cargo clippy --release --locked --all-targets -- -D warnings`. For the full legacy compatibility suite, install the matching optional Python dependencies and run `python -m unittest discover -v` and `cargo test --release --locked`. Tests drive the desktop without opening a window or audio device. See [session checks and measurements](SESSION.md), [working on Roomful](AGENTS.md) and [next steps](TASKS.md).

## License

You may use Roomful under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).
