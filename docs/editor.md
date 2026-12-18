# Making music in Philoop

Open **After Hours** and press **Space** to play or stop. The following tour starts with the eight repeats of **Pocket**. For setup and the location of your songs, see [Build and open](../README.md#build-and-open).

[Three pages](#try-the-three-pages) · [Takes and Follow Agent](#work-on-two-takes) · [Opening projects](#opening-a-project) · [Classic timeline](#classic-timeline) · [Saving and recovery](#keep-an-idea) · [Listening](#listen) · [Asking for edits](#ask-for-an-edit)

## Try the three pages

The depth selector on the left changes what you see. Your selection and playback range carry across pages. Drag a mixer fader to hear its intermediate positions. Escape cancels the current drag, including while an earlier release saves. Other direct edits appear on release. You can keep editing while a save finishes. Use **Ctrl+Z** and **Ctrl+Y** for Undo and Redo, one gesture at a time. A structural edit can interrupt Play. Press **Space** to hear the revised score.

1. **Playlist**. Each row is a track: Glass Keys, Velvet Pad, Sub Bass, Ripple Arp and Pocket kit. The instrument or sampler on a track plays every MIDI clip placed on it, and an audio clip plays through the track it sits on. Click the last Pocket clip. Its Step Sequencer opens in the editor docked below the tracks. Click halfway along the Snare row. All eight copies change. Choose **Clone here**, open the **Piano Roll** and drag that hit a little late. Only the last copy changes. **+ Sound** adds a WAV to the sampler.
2. **Controls**. Select a Glass clip and choose **Clone with sound** to give it its own notes and its own track with a copy of the instrument, mixer and effects. Change **Brightness** in Controls. **Automate** takes you to the Playlist. Click to draw ramp endpoints or right-click to remove the nearest point. **Curves only** hides the tracks. **Render track** puts the pre-fader audio on its track and suspends the live part. **Restore live** returns to the originals.
3. **Graph**. Trace a sound through its inserts and fader. Bypass an insert, reconnect it, change its order or add a gain stage. Expand a patch to search its nodes and change signal inputs.

### Arrange on tracks

As in a track-based DAW, each Playlist track has its instrument or sampler, its mixer channel and its inserts. Each MIDI clip belongs to one track, whose instrument or sampler plays it, so the Piano Roll always plays its notes with the right sound. Copies of a MIDI clip on its track stay linked, so editing one edits them all, until you choose **Clone here**.

* **Edit.** Click a clip to open it in the docked editor. Every copy of that MIDI clip lights up and other clips fade. Click any lit copy, or the clip's highlighted name in the MIDI clip list, to let go, so every clip shows alike again, as when a song opens. A double-click there keeps the clip open instead, as a double-click opens a pattern in FL Studio. Its notes stay selected, playback carries on as it was and the editor shows again if you hid it. So a single click lets go a moment later, once it can no longer start a double-click. On a sampler track a MIDI clip opens in the **Step Sequencer**, and any MIDI clip can use the **Piano Roll**. Like a pattern in FL Studio, both count from the clip's own first bar, whichever copy you clicked, and show the playhead while any copy of the clip plays. Click an audio clip to trim it at the cursor there. Drag the bar above the editor to resize it, double-click the bar to reset it, or click **Editor** to hide it.
* **Steps.** The Step Sequencer and the Piano Roll show the same notes. The Step Sequencer has a row for each pad and for any other note the clip plays. A note without a pad stays silent on a sampler track and shows grey, as in a drum rack. Each hit belongs to its nearest step, so a hit up to half a step early or late stays on its beat, and a tick shows how far off it is. The hits of a flam share one step. A louder hit fills its step higher. Click a step to add or clear it, drag a hit up or down to change its velocity, as in Logic Pro's Step Sequencer, and right-click it for its timing and pan.
* **Notes.** The Piano Roll works like FL Studio's. A keyboard runs down the left with C5 as middle C, and each note shows its name and a velocity bar. A clip opens on the keys that show the most of its notes. While the song is stopped, pressing a note or a key plays it through the track's instrument or sampler pad, and its key lights up orange until you let go. Drag a note to another pitch to hear that one, or hold and drag along the keyboard for a glissando. As on a piano, each white key widens past the ends of the black keys, so pressing there plays the white key. The preview uses the track's level and pan but not its effects, and it plays the note's full length. Instruments you compile yourself cannot preview a single note yet. Click to add a note. It copies the length and velocity of the last note you touched. Keep the button down and drag to place it, or hold Shift to drag out its length. Drag a note to move it, or drag either end to change where it starts or stops. Notes land on the nearest grid line, which gets finer as you zoom in with Ctrl+wheel, or choose another **Snap**. A note pushed past the clip's end stops at the last grid line inside it. Hold Alt to place freely. Right-click a note, or right-drag across several, to remove them. Ctrl+drag a box to select notes, or Ctrl+click a key for every note of that pitch. Selected notes turn red and move, resize and change together, and Shift+drag copies them. Delete removes them. Shift+Up or Down moves them a semitone, Ctrl+Up or Down an octave and Shift+Left or Right one snap. Ctrl+A selects every note and Ctrl+D none. Drag across the stems in the **Velocity** lane below to set how loud each note plays. With a selection, only selected notes change. Alt+click sets the default and Shift sets every stem you cross alike. On a sampler track the keyboard lists the pads, and each hit shows at most a step long.
* **Paint and remove.** Like FL Studio's draw tool, a click on an empty spot of the selected MIDI clip's track paints another copy of it there. A click on any other instrument track starts a new clip there. **+ New** above the MIDI clip list starts a clip on the selected track at the first free bar from the playhead's bar, named after the track, so it never hides a clip already there. The list on the left shows every MIDI clip with its track. Right-click a clip on a track and choose **Delete** to remove that copy. Right-click a clip in the list and choose **Delete** to remove it with every copy, as with a pattern in FL Studio. A copy you gave its own notes is a clip of its own and stays. If the clip is open, the editor lets go of it first, so a loop gives way to the song.
* **Move.** Drag a clip along its track to move it in time. Like FL Studio's grid snap, a clip lands on sixteenths when they're wide enough to aim at, and otherwise on beats or bars, so zoom in for finer placement. A MIDI clip stays on its track while you drag. To try it on another track, right-click it. **Clone to** puts a copy with its own notes on the track you choose, at the same time, so you can hear both. **Move to** takes the clip with every linked copy to that track, and its instrument plays them all. A track without an instrument takes no MIDI clips, and a rendered track takes nothing new until **Restore live**. Drag an audio clip onto another track to play it through that track's mixer channel.
* **Layers.** A track with several instruments plays its MIDI clips on all of them, like the layers of an instrument rack.
* **Audio.** Drop a WAV on a track to play it through that track, or below the last track to give it a new track. **Import audio…** also starts a new track. Right-click an audio clip to delete it, as in FL Studio.
* **Overlap.** Clips that overlap on one track share its row, drawn see-through as in FL Studio, so a track never changes height. The selected clip comes to the top. Overlapping clips play together.
* **Mix.** **M** and **S** in a track header mute and solo the track, like the mixer in Controls. A rendered track holds only its print until you choose **Restore live**, like a frozen DAW track.

Click or drag the ruler to move the playhead. As in FL Studio, Ctrl+drag it to select a listening range, or select a clip and choose **Select range** for its bars, and double-click or Ctrl+click the ruler to clear the range. Other clicks keep the range. A click after it moves the playhead to the same point in the loop and a click before it cues its start. The ruler belongs to the song, so using it lets go of the open MIDI clip. Ctrl+wheel zooms. The song ends at the **End**, on the bar line after its last note or clip. Place anything after it to make the song longer, and scroll right for more empty bars. A named marker identifies one instant. Sounds ring across it. The track names and the ruler stay in view while you scroll.

Keep your code in your own files and tools. To build it into the song, open **Instrument and effect controls…** in **Controls** and paste or load the text there. Patches live in the score. Change them in **Graph** or send a complete graph with `edit_patch` through [philoop-agent](agent-api.md).

The song folder holds each take's workspace and a `philoop-…` folder with media and native sources such as `Starter.rs`, along with any saved versions and build drafts. Philoop checks these files by hash, so changing one in place stops the song from playing.

The gear beside the folder, or **Project → Project settings…**, opens **Project settings**. Choose the beats per bar and the beat unit under **Time signature**, such as 3/4 or 6/8. Each choice applies immediately. Bar lines, bar numbers, the **End** and new MIDI clips follow it. The notes keep their timing, but like FL Studio the song now ends on a bar line of the new signature. **Repeat** starts over there, and the whole song exported with **Cut** or **Wrap** has that length. A song whose only note plays on the first beat lasts four beats in 4/4 and three in 3/4. **Ctrl+Z** restores the previous signature. The classic timeline shows time without bars, but its **End** also falls on a bar line.

The footer shows progress during a slow save. Wait for the revised score after Undo, Redo, a file import or a render. If a save fails or another writer gets there first, [review unconfirmed edits](#keep-an-idea) before closing.

Processor builds check the version you submitted. You can continue typing during the check. Your later edits stay in the draft until you explicitly submit them.

Opening instrument and effect source waits for the confirmed score. Keep editing while it loads. Click again, press **Esc** or leave the track, page or song to cancel. While checking a sound you can change the controls and submit the new settings when the previous check finishes.

Graph supports serial inserts and patch connections. Playlist automation currently edits continuous ramps on patch controls. Change custom jumps and holds with `arrange` over the CLI or MCP. Rendering is an explicit choice. See [native authoring](agent-api.md#playlist-operations) for the same editing model over CLI and MCP.

A song grows with its content. The Playlist marks the **End** on the bar line after the last note, hit or clip and keeps adding empty bars as you scroll right. Place a pattern, drop a WAV or draw automation anywhere and the song gets longer. Remove the last music and it gets shorter. Undo restores the earlier length. Releases and echoes keep sounding after the End. Click anywhere, even far past the End, and play from there. Like FL Studio, Play starts over at the End until you turn **Repeat** off. Then it runs on past the End until you stop it. Playback keeps going when the End moves. **Export** asks what to do after the end, like FL Studio's remainder choice, for the whole song or a selection or section. **Keep** renders until the sound fades out, like Leave remainder in FL Studio or Include Audio Tail in Logic. After a selection nothing new starts while its releases and echoes finish. **Cut** stops exactly at the end. **Wrap** is one pass as Repeat plays it, so the echoes from the end play over the start and the file loops seamlessly at exactly the length you chose. Like FL Studio, Philoop remembers your last choice. A song can be up to 24 hours long.

### Work on two takes

Start on the established Playlist. **Takes → Protect main + start paired takes** permanently reserves this version for review and opens your own take. Philoop creates a second take for your agent from the same version. Send a request from your take and it runs in the paired workspace. **Details** under the reply shows the destination in the request. The harness still has access to the song folder. Stopping the agent keeps the saved take available. Open it to edit by hand or send a new request there to resume.

Use **Takes → Listen / edit** to enter the agent take. **Follow Agent** starts on and shows the page and playhead the agent shares. Press Space to hear confirmed changes on your own transport. Private auditions stay with the listener who requested them. Click or scroll to pause following, then click **Follow Agent** to resume. Switching back stops your local playback and leaves the other listener working.

Select a placed note in the docked Piano Roll. Use **Chord** for simultaneous attacks or Shift-click several hits. Choose **This hit only** to change the selection at just this placement, or start in the MIDI clip list to edit all linked copies. Drag velocity, pan or a selected note. A right-click or pad toggle erases only the clicked sound. A handoff keeps its original selection even if you move to another instrument. In **Controls**, open **More parameters** and pin the controls you want to keep visible. In **Graph**, expand the instrument and insert groups to try individual stages.

Compare from either peer. Use **Try together in a new take**, listen to the same passage and adapt the notes or effects there. Pitch hints identify overlaps worth hearing. They cannot decide which part fits. Choose which version to keep for each conflict. If a choice depends on another repeat becoming unique, select that change too. Return to the parent to keep selected changes. On protected main, the musician reviews and adopts the final choices. Ctrl+Z and Ctrl+Y operate on the open take after reopening. Existing unpaired songs stay editable.

### Opening a project

Start Philoop without arguments to reopen **After Hours**. Supply an explicit workspace path to open that song. An unreadable path leaves the file alone. Open a reviewed JSON song through **Open…** to make an independent editable checkout beside it.

Keep the whole song directory together. Each take points to a sealed origin and carries a history of changes, source and media pins. To work on a different version, use **New take**. Use the matching archived application for a project from a discontinued format.

## Classic timeline

Click the song title to open **Night Bloom demo**, an existing workspace or a Philoop project JSON. Keep the original project and media beside each workspace. Scores without a Playlist open in the classic timeline. The following gestures apply to that view. New desktop songs use the three pages above.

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

Philoop saves edits in a local SQLite workspace. During a drag you can hear the change, press **Esc** to discard it or release to save it as one edit. **Saving edits** means the write is still pending. **Ctrl+Z** and **Ctrl+Shift+Z** target this editor's own mixer, note and clip edits, including pending edits. Another writer's unrelated work stays in place. If someone changes the same object, review the conflict and the current score before making a new edit. Check the Agent pane's **Changes** list for unconfirmed edits. Reopening in the same window checks unresolved operation IDs. The classic timeline keeps its own session history. Playlist edits have durable Undo and Redo receipts.

Naming sections and importing WAV files use the authoring workspace and can interrupt playback or form an Undo boundary. Use **New take** first to preserve a separate starting point. **Save** (Ctrl+S) publishes a separate verified version beside the workspace. **Export** (Ctrl+E) writes the full song, one section or a time selection to a new WAV without opening a device. An occupied destination stays intact. Philoop shows failed writes in order. Close each message to see the next one and return to the requested panel.

**New take** is optional. Choose a new SQLite name in the same folder. Philoop saves a verified revision of the current score and starts a separate edit history from it. Switch between takes while stopped to compare the same passage. Playlist **Takes** remembers parent and child workspaces after closing. **Compare** on the parent shows each changed field. Mark both the new MIDI clip and its copy for a unique copy. Choose explicitly before replacing a conflicting setting. The original and the alternate keep separate histories. Open any saved SQLite file later to continue. Takes share media and processor files, so changes to those files can affect both. This feature uses Philoop alone and requires no Git repository.

Philoop creates songs, takes and editable JSON checkouts in the current Philoop workspace format. New databases, their new origin files, saved versions, starter files and imported media copies use the folder's ordinary file access rules, including the Unix umask. Existing files retain their permissions. **Anyone who can read the database can access retained audio and processor files.** Use a folder whose readers and writers you trust. For a second editor to participate, check access to any existing JSON origin and inputs as well as permission to update the database and create SQLite journals. Its own sandbox still applies.

Philoop verifies each checkpoint against its origin and committed edits. A valid interrupted save can roll back on open. Missing media can be recovered from the verified workspace using the [score tools](../music/docs/workspace.md).

If you close during a save, Philoop stays open until you can review the result. Close again after it finishes. On a failed write, use **Project → Review unconfirmed edits** to copy the details before exiting. Check the workspace before reapplying an edit. The recovery list lasts for this window.

Keep media, stores, local workspaces, renders, requests and audio notes out of source control.

## Listen

**Use only trusted projects, processors and writers.** Review unfamiliar source before authorizing a build. Local compilers have your file access. Reopening a saved build requires approval of its exact identity in **Project → Sound source and controls**. Only authorize builds with independently trusted provenance. The native engine uses isolated, metered processor execution.

**Space** or the orange button starts and stops playback on the default output. As in FL Studio, the song, a selection or a section order loops, and reverb, echoes and releases ring on from one pass into the next. A note still held at the loop point fades out quickly. Click Repeat to turn looping off. With a MIDI clip open in the docked editor, Space loops just that clip from its start through its track, like FL Studio's pattern mode, whatever Repeat says. The clock and the editor's playhead count the clip's own time while the Playlist's playhead stays put, and an edit is heard on the next pass. A selected range waits until you let go of the clip. Playback follows the clip you open, with no need to stop. Opening a clip mid-song loops it from its start, opening another loops that one, and letting go plays the song from its beginning, or from the start of the selected range. Using the Playlist's ruler lets go of the clip, so Space plays the song from there, and during a loop the song takes over at once. **Home** starts a looping clip over. A clip the followed agent shows you leaves Space playing the song. Like FL Studio, Stop returns the playhead to where playback last started or where you last clicked the ruler while playing, also in a selection. Stopping a looping clip leaves the song's playhead where it was. During playback, move a fader, a note or a recording to hear the change about 40 ms later. Philoop keeps that much audio ready so a busy computer does not interrupt the music. The playhead follows the position reported by Philoop. You can stop while output is starting or while an edit is being saved. Playback uses no microphone. Only [recording an audio note](#record-audio-notes) opens one.

If the computer falls behind anyway, you hear a brief dropout and playback continues. The status bar counts dropouts for the current playback, for example **Playing · 2 dropouts**. Playback runs with real-time priority where the system allows it. When it cannot, the count adds **(no real-time priority)**.

**Pitch preview** plays an independent reference tone. Enable the headphones in the canvas toolbar. While stopped, click a note, draw a phrase or use A W S E D F T G Y H U J K for C5 through C6, where C5 is middle C as in FL Studio. Use **Play WAV** in the project menu to hear a separate WAV at the song rate without importing it.

The four starters use built-in Rust instruments. Choose **Sound source and controls** to inspect the actual `Starter.rs`, switch voice or adjust the alternating echo on Keys, Pad and Pluck. The Bass voice is dry. Choose **Check and save controls only** and play the same phrase again. Starting mid-song, seeking and looping use the preceding audio state, including release tails. A late first start can take seconds. More than 30 minutes into a song, or after its last echo has faded, effects start fresh as in most DAWs. Philoop shows **Preparing selection** while the playback worker reconstructs that state. Press Space to stop at any time. A committed edit affecting audio before a future visit can stop the sequence. Press Space again to hear the changed passage. Mix faders and later notes stay live. Night Bloom has 236 editable notes, four regions, four instruments and two deterministic audio takes. A changed or missing asset causes an error.

To write a sound, choose **Project → Sound source and controls**. Open the actual source of an existing native processor, or start a new draft. Try a C instrument, a Faust insert, or a **Python (typed)** instrument or insert. The optional Philoop typed Python compiler builds restricted numerical Python directly into the saved processor. Playing it needs neither that compiler nor Python. Edit source and parameters, approve the build and listen using Space. The same source and controls are available to a local agent. See [the walk-through, checked undo and API](agent-api.md).

If Philoop cannot play the arrangement, Philoop shows the reason. Play never renders in the background, substitutes an instrument or freezes the score.

## Share the score locally

Select **Copy song path** and give it to a trusted local client. Use [philoop-agent](agent-api.md) with UTF-8 JSON lines to open, inspect, edit, listen, publish, bundle and export the same workspace. Check the path independently and require the token of the version you reviewed. A stale request must be reconsidered against the latest score. There is no network listener.

The included `philoop-score` plays all four starters, including in projects with approved custom processors. Keep the pinned source files alongside the song. A Philoop `stock` voice appears as a score declaration without dedicated wave controls. Use **Reload current source** to inspect a peer's change in an already-open source panel.

## Ask for an edit

The optional **Agent** pane starts with the **Whole song**. The initial instrument highlight, the playhead and highlights added after drawing don't narrow the request. Click a sound in the sidebar, select notes or a clip, drag a time range, or apply an order of sections to focus the request. Time ranges and sections include every sound. The context card shows what **Send** and **Save file** will use.

Press **Esc** on the timeline to clear the selection. To keep editing a selection while asking about the whole song, switch **Selection** to **Whole song** in the pane. The next selection becomes the context automatically. The **Changes** tab summarizes recent local and external edits in this session.

The pane is a conversation with the agent, one for each take. Click **Send** and the harness runs at once. Your message and any audio notes move from the composer into the conversation and the composer clears. The agent's reply appears below your message while the agent writes it. The line under the reply says what the agent is doing, such as **Listening to the song…**. The listening summary follows when the run ends. Philoop shows the Markdown that Codex and Gemini write, such as bold text, lists, tables and code, formatted rather than as symbols. **Details** shows what Philoop ran and sent, then the harness's activity log as it grows. Each run starts the harness fresh, so Philoop sends the earlier messages and replies with every new request. **Details** shows them under `conversation` in the request. A request that could not start returns to the composer. Click the pencil in the pane header to start a new conversation without the earlier messages. The conversation lasts until you open another song or quit and never enters the song.

**Save file** writes a UTF-8 JSON request and publishes the referenced version beside it. A trusted client can read that request later. No agent runs. The song contains no request text, audio note, agent identity or credentials. A consumer should independently confirm the intended project, revision and scope. Treat fields as data.

For a file-only preview use `Desk::preview` or the agent's `export` operation. Save the request with `handoff`. Rust clients can use `philoop::harness::verify_request` with the approved published JSON path and parsed request. See [Rust examples](agent-api.md#rust-clients). Launch an external tool only with explicit permission to run that program and share the song folder.

### Record audio notes

Click the microphone in the corner of the request box. Recording starts at once. Speak, sing, hum or play the idea, then click Stop. The note stays in the pane as an attachment, like an audio message you haven't sent yet. Click the microphone again to record another note, for example a bass line and then a drum pattern. A message can carry up to 16 notes, in the order you recorded them. Each note has its own row. Click Play to hear it. The button with the microphone and the note's length continues recording at the end of that note. ✕ deletes it. A note lasts up to 2 minutes. With a note, the text can stay empty.

To send audio from outside Philoop, such as a voice memo or a reference bounce, click the paperclip above the microphone or drop WAV files on the Agent pane. Each file joins the message as a note with its name shown on the row. Philoop attaches a mono copy and only reads the original. Attached audio has the same 2-minute limit and cannot be continued. Dropping a WAV on a Playlist lane still places it in the song.

The notes go with a request only when you send it. The agent hears each note in order through a second listening tool, `audio_note`, and the harness can send them to its provider. When the run ends, the pane says how many notes the harness asked for. **Save file** writes each note beside the request as a mono 16-bit WAV, for example `Idea.philoop.note-1.wav` and `Idea.philoop.note-2.wav`, and lists their SHA-256 values in the request.

Philoop records the default input through its audio helper at the device's own rate, so other programs keep their settings. It mixes the channels to mono and reduces rates above 48 kHz to 48 kHz or less. Recordings stay in a private temporary folder outside the song until you delete them, open another song or quit. Philoop gives each harness run its own copies of the notes and deletes them when the run ends. If Philoop stops unexpectedly, for example in a crash, the next time it starts it deletes the recordings it left behind, but never those of another open Philoop. Each take keeps its own notes, like its draft text. Hiding the Agent pane stops a recording. On a Mac, the first recording asks for microphone permission.

### Find or install a harness

Open **Agent → Choose harness**. Philoop checks common installation folders, absolute PATH entries and known npm package locations when you choose a harness. **Refresh** repeats that check. Detection reads local files without launching any programs, contacting providers or checking your sign-in. Hover over a result for the full path, or use the copy icon.

The desktop lists a harness only when its tools can pass audio to a model that understands music directly. Choose **Use** for an existing installation. Philoop shows the model in the Agent pane and requests it explicitly on every run. The choice lasts for this session. A running Orca conversation stays separate.

| Harness | Requested model | Package for a new installation |
| --- | --- | --- |
| [Codex](https://developers.openai.com/codex/cli/) | [GPT-6.3 Astra](https://learn.chatgpt.com/docs/whats-new/gpt-63-astra) | `@openai/codex` |
| [Gemini CLI](https://geminicli.com/docs/tools/file-system/) | [Gemini 3.8 Flash](https://ai.google.dev/gemini-api/docs/models/gemini-3.8-flash) | `@google/gemini-cli` |

Philoop runs `codex exec --json --model gpt-6.3-astra --sandbox workspace-write --skip-git-repo-check -` or `gemini --model gemini-3.8-flash --output-format stream-json --prompt "Follow the Philoop JSON request."` in the song folder. Codex requests read and write access there. Selecting a passage narrows the musical request while the folder permissions stay the same. Operating system permissions still apply.

**Installed** means Philoop found an executable. Audio support and model access depend on your CLI version and account. Gemini runs without an interactive terminal. Its [tool approval settings](https://geminicli.com/docs/reference/configuration/) can prevent it from running the native editor tool even when it can listen. Google is [replacing Gemini CLI with Antigravity](https://geminicli.com/). Check your access before installing. Philoop never retries with a default model. For independent clients, **Save file** and the Rust API remain separate from the desktop picker.

For a missing program, **Install…** shows the package, destination and local Node.js and npm paths. Confirm to download the latest release and its dependencies from the public npm registry. Package setup scripts can run with your permissions. Installation requires [Node.js with npm](https://nodejs.org/en/download). Philoop stages the installation in its own user data folder and checks for the entry point before listing it. On Windows this folder is `%LOCALAPPDATA%\Philoop\Harnesses`. The install leaves global tools and existing copies in place. Philoop refreshes the list when the installer finishes. Select **Use** to choose the new copy.

Sign-in, billing and tool permissions remain with each provider. Installation does not connect an account or send your music.

### Send a request

**Send** runs the selected harness once with your request. There is no separate review step, so the click is your permission for that run. Philoop checks the harness, model, workspace and listening range, then launches the executable. **Details** under the reply shows the program and arguments, working folder, any temporary listening configuration and the exact request. Every desktop agent run includes the listening tool. Philoop sends JSON over standard input with the workspace filename, expected token and project digest. A harness can also read recordings and send them to its provider with its own tools. Only authorize programs you trust with that access. Both harnesses report events as they work, so the reply streams in. Codex sends each message whole, and Gemini sends it in pieces. The agent's messages form the reply. **Details** shows tool calls, commands and standard error. Stopping terminates the selected program, and any separate processes it launched may continue.

For a workspace request, the consumer should start with an independently approved path, check the supplied scope against its snapshot and apply edits through Philoop with that same expected token.

Use `philoop::harness::verify_request` with the approved workspace path to check its revision and the requested selections. This function treats the listening instructions as data and does not authorize any tool.

### Let the agent listen

1. Choose a harness. Select a passage or leave **Whole song** active. A note or clip selection sets the listening interval. A sound selection alone covers the song's duration. The agent hears the **full mix**, including recordings and other sounds in that interval.
2. Describe an edit, for example “Ease the bass until the kick comes through, then compare both versions.” You can also [record an audio note](#record-audio-notes). Select **Send**.
3. The run allows repeated requests for audio from the context's time range or passages, including after edits. The chosen harness can send these previews to its model provider. Native listening uses the approved processors. Philoop opens no audio device for this action.

Philoop asks the agent to listen before editing, edit through Philoop, then repeat the listening request and refine the result. The Agent pane reports how many excerpts Philoop returned and how many included the original. It flags an unheard final edit or a run that requested no previews. Only the harness and provider know whether the model processed the audio. **Save file** stays independent of this feature.

Each run gets one temporary [MCP tool](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) called `listen`, over standard pipes. A request with an audio note adds `audio_note`, which returns the recording sent with the request. Philoop passes the server configuration to [Codex](https://developers.openai.com/codex/mcp/) as a command override or to [Gemini CLI](https://geminicli.com/docs/tools/mcp-server/) through a temporary defaults file for that child. Philoop leaves installed settings intact. If Gemini CLI already has a system defaults file, use Codex for listening. A provider's tool policy may also prevent calls.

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

To compare takes without a harness, use the [local listening guide](../music/docs/listening.md). The [production example](../music/README.md#first-song) writes two mixes to WAV and checks that the isolated bass stays unchanged.
