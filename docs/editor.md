# Making music in Philoop

Would a second hit sound better a little later? Try it in a new song. Philoop opens at 140 BPM with one empty **Sampler** track, no clips and **Master**.

1. In the Playlist, drop a short drum sample (WAV or AIFF) on the **Sampler track header** at the left.
2. Double-click the empty lane at bar 1. Philoop opens a one-bar MIDI clip in the Piano roll. With **Draw** (**P**), click the **C5** row on beats 1 and 3. C5 plays the sample at its original pitch.
3. In the Playlist above the notes, **Ctrl+click** the clip, press **Ctrl+L** to set the range and press **Space** to hear that bar repeat.
4. In the Piano roll below, drag the second note a little to the right. Use **Ctrl+Z** to hear the original again. Press **Space** to stop. To add another drum sound, give it its own Sampler track.

For setup and the location of your songs, see [Build and open](../README.md#build-and-open).

[Workspace](#the-workspace) · [Browser and drops](#the-browser) · [Loop a passage](#loop-a-passage) · [Playlist](#playlist) · [Piano roll](#piano-roll) · [Mixer](#mixer) · [Instrument window](#the-instrument-window) · [Playlist songs](#playlist-songs) · [Opening projects](#opening-a-project) · [Saving and recovery](#keep-an-idea) · [Listening](#listen) · [Asking for edits](#ask-for-an-edit)

## The workspace

The top row holds **FILE**, **EDIT**, **ADD**, **VIEW**, **OPTIONS** and **HELP**, Play, Stop, Repeat, tempo and clock. Click the clock to switch between elapsed time and bars, beats and steps. The second row has the hint bar and global **Snap**. Hover over a control to see what it does.

The [browser](#the-browser) fills the left side below the toolbar. The **Playlist** stays at the top right. Its tools and **▸** menu sit above the ruler. Drag the horizontal divider to give the Playlist or the pane below more room.

The lower pane opens on the **Mixer**. Click **Mixer** or **Piano roll** at the left of its header to switch views. **F9** shows the Mixer and **F7** shows the Piano roll. Press the shortcut for the visible view again to collapse the pane to its tabs. Either shortcut or a tab click reopens it. Double-clicking a MIDI clip also opens the Piano roll on that clip. Local shortcuts apply to the pane or floating window you last clicked.

Click an instrument's name on its Playlist track or an effect's name in the Mixer to open its floating window. Drag the title bar to move it, or an edge or corner to resize it. Hold **Alt** to avoid snapping. The title bar buttons minimize and close the window. **VIEW → Close all** (**F12**) closes all floating windows.

Check **Detached** in a plugin's **▸** menu to move it to another monitor. The window stays above the main window and hides when you minimize Philoop. Shortcuts and file drops work there too. Uncheck **Detached** to bring it back.

Philoop remembers the browser widths, lower pane height and tab, which panes you collapsed and the floating window layout. **VIEW → Default layout** opens the browser and restores the Mixer to about 40% of the workspace height.

**Ctrl+Alt+Home** toggles resizing from the left edge of clips and notes. **F2** renames and colors the selected track in the Playlist or Mixer, or the open MIDI clip in the Piano roll. **Esc** cancels a drag. **Ctrl+Z** and **Ctrl+Y** undo and redo your edits. You can also edit the working copy through [philoop-agent](agent-api.md#playlist-operations) over the CLI or MCP, or from an agent session in the browser. The desktop follows saved changes.

### The browser

Click the round triangle button at the top left to hide the browser. The button stays on a thin rail so you can reopen it. **Alt+F8** and **VIEW → Browser** do the same. Drag the right edge to resize it. Drag left past its minimum width to collapse it to a rail, then right to reopen it. Right-click the divider to switch widths. Drag the divider between panes to resize the sidebar.

- **Agents** lists the open song's agent sessions. Click **New session** to choose a harness (or offline file-only mode), model, reasoning effort and optional name in a modal, then click any created session to open its conversation. See [Ask for an edit](#ask-for-an-edit).
- **Categories** lists **Instruments** (Sampler and PACT instruments from the User Library and Places) and **Audio effects** (Gain, Lowpass and PACT effects from the same locations).
- **Places → Current project** lists **Tracks** and **Changes**. Click a track to select it in the Playlist and Mixer. Double-click to open its Instrument window or focus the Playlist for an audio track or bus.
- In **Places**, choose **Add folder…** or drop a folder on the browser. Browse its subfolders, WAV and AIFF samples and `.pact` plugins. Right-click **Remove from sidebar** to remove a folder from the list. Its files stay put. Missing folders appear dimmed.

**Ctrl+F** searches sessions and messages, instruments, effects, track names and files in your folders. Results show where they came from. Press **Esc** in the search field or click **✕** to clear it. Philoop remembers the browser's visibility, widths, folders and selected label.

Click a WAV while stopped to preview it for up to five seconds. Double-click to load an item.

| Double-click | What happens |
| --- | --- |
| Sampler or a PACT instrument | Adds an instrument track at the end of the Playlist, with its own Mixer strip. |
| WAV or AIFF | Loads the sample into the selected Sampler. With any other selection, creates an audio track with the clip at the song position. |
| Gain, Lowpass or a PACT effect | Fills the selected Mixer strip's first free FX slot. |

Right-click a sample for **Open in new Sampler track**, **Open in new audio track** or **Load into selected track**. The last choice is available on instrument tracks and replaces a PACT instrument with a Sampler.

#### Where to drop sounds

Drag from the browser or drop a file from your computer. In the Playlist, the **header** is the box with the track name on the left. The **lane** is the space to its right, under the ruler.

| Drag | Drop here | Result |
| --- | --- | --- |
| An instrument | Below the last track, or in empty Mixer space as in FL Studio 2025.1 | A new instrument track and strip. |
| An instrument | An instrument track's header or lane | Replaces the instrument, as in Logic and Bitwig. Clips, mix settings and effects stay in place. |
| A sample | Below the last track, under the ruler | A new audio track with a clip at the snapped drop time. |
| A sample | An audio lane or header | A clip on that track, at the snapped drop time in the lane or the song position on the header. |
| A sample | An instrument track's header or its Instrument window | A Sampler playing the sample, replacing any PACT instrument there. The track keeps its clips and mix. |
| An effect | A Playlist header or Mixer strip | The first free FX slot on that strip. |
| An effect | A specific FX slot | Fills that slot or replaces its effect. |

An instrument dropped on an audio track or bus gives the hint **Instruments go on instrument tracks**. A sample dropped on an instrument lane or bus gives **Audio clips go on audio tracks**. Neither changes the song. Drop several files on the Playlist to start them on successive rows. WAV and AIFF files keep their original sample rates.

### Loop a passage

In any pane or window, press **Space** to play from the song position. Press it again to stop. Click the Playlist ruler to move the playhead. **Ctrl+drag** on the ruler to choose a range or double-click it to clear the range.

To loop the time covered by clips, go to the **Playlist** and choose **Select (E)**, click a clip and **Shift+click** to add others. Press **Ctrl+L**. The range runs from the earliest selected start to the latest end, including gaps. You can mix MIDI and audio clips. With no clips selected, **Ctrl+L** leaves the range alone.

**Repeat** is on by default. Press **Space** to loop the range and hear every track in the mix. To hear a clip on its own, select just that clip, press **Ctrl+L** and solo its track. Turn **Repeat** off to play the range once. In the Piano roll, **Ctrl+L** applies Quick legato to notes.

**Ctrl+Space** pauses in place. Press Stop again while stopped to return to the start of the song or range. **Ctrl+H** stops all sound.

### Playlist

The **Playlist** arranges clips in time. As in Ableton Live, Logic and Cubase, keep MIDI and audio on separate tracks. Each **instrument track** plays its MIDI clips through one instrument. An **audio track** plays recordings. A **bus** receives other tracks and takes no clips. Each track has a matching Mixer strip in the same order.

#### Tracks

Under the last track, use **+** beside **Drop an instrument or sample here** or use **ADD** on the toolbar. Choose **Instrument track** and a Sampler or PACT instrument, **Audio track** or **Bus**. **ADD → Marker** marks the song position.

A header shows the track's color, kind, name, level, mute light and **S**. Click the instrument name to open its controls. Click the header to select a track, **Ctrl+click** to add or remove one, or **Shift+click** to extend the selection across tracks. The Mixer follows the selection. The [mute, solo and grouping controls](#mixing-tracks-together) work in both panes.

Right-click the header for **Rename & color** (**F2**), **Instrument** to replace the sound, **Output** to choose Master or a bus, **Group selected tracks** (**Ctrl+G**) and **Add track**. **Clone track** (**Ctrl+Shift+B**) puts an independent copy just below, including its clips, effects and routing. **Move up/down** (**Alt+Up/Down** or **Shift+wheel** over a header) moves the track and strip together. **Delete track** removes its clips, instrument and effects too. Deleting a bus removes sends to it. Tracks that used it as their output return to Master.

#### Drawing and editing clips

- **Draw (P)** makes an empty one-bar MIDI clip when you click an empty instrument lane. Drag before releasing to position it. **Paint (B)** makes one empty one-bar clip per bar crossed. The magnet sets snap to **(main)**, **Line**, **Bar**, **Beat**, **Step** or **(none)**. **(main)** follows the toolbar. Hold **Alt** to bypass snap when drawing or moving.
- Double-click a MIDI clip to edit it in the [Piano roll](#piano-roll). As in Bitwig, double-clicking an empty instrument lane makes a one-bar clip and opens it. Double-click an audio clip for gain, pan, pitch, fine tuning, reverse, mute, start, duration, audio track and color. **9** reverses selected audio clips and **7** or **8** lowers or raises pitch by a semitone.
- Click a clip to select it. **Shift+click** adds or removes it. Use **Select (E)** or **Ctrl+drag** to draw a selection box. **Ctrl+A** selects all clips, **Shift+I** inverts the selection and **Shift+C** selects clips sharing the same notes or audio take. Press **Esc** or click empty space with **Select** to clear the selection.
- In **Draw**, drag a clip to move it in time or to another track of the same kind. A MIDI clip plays the destination track's instrument. Drag an edge to trim. **Slip (S)** moves the contents inside the clip. **Slice (C)** cuts across clips. Hold **Shift** for a vertical cut, **Alt** to cut off the grid, or right-drag to discard the shorter part.
- Click a clip's top-left menu button or right-click with **Select**. A MIDI clip offers **Open in Piano roll**, **Rename…**, **Color**, **Duplicate**, **Duplicate linked**, **Unlink** when linked, mute or unmute, and **Delete**. Audio clips offer **Properties…**, **Duplicate**, mute or unmute, **Reverse** and **Delete**. Right-click with **Draw** to erase, or sweep across clips with a right-drag or **Delete (D)**.
- **Mute (T)** toggles clips without muting their whole track. **Alt+M** mutes the selection and **Shift+Alt+M** unmutes it. Hold **Playback (Y)** on the grid or use **Alt+right-click** with Draw to hear the song at the pointer. Release to stop.

#### Copies, links and groups

| To do this | In the Playlist |
| --- | --- |
| Copy to a new position | **Shift+drag** with Draw. For a copy at the playhead, **Ctrl+C** then **Ctrl+V**. Use **Ctrl+X** to cut. |
| Repeat a phrase | **Ctrl+D** or FL Studio's **Ctrl+B** puts a copy immediately after the selection, preserving the spacing between clips. |
| Repeat with shared notes | Select only MIDI clips and choose **Duplicate linked** (**Ctrl+Alt+D**), like Bitwig's Duplicate as Alias. A link symbol marks each linked clip. |
| Give one repeat its own ending | Select it and use **Unlink** (**Ctrl+Shift+V**). The notes sound the same until you edit them. |
| Join clips | **Ctrl+J**, as in Ableton Live and Logic, merges selected MIDI clips on one track into one independent clip. Muted clips contribute no notes. Slicing a MIDI clip also gives each piece its own notes. |
| Move clips together | **Shift+G** groups clips, **Alt+G** ungroups them and **Shift+Alt+G** toggles group handling. |

Ordinary copies own their notes, as in Ableton Live and Logic. Change a hit in the second bar and the first stays put. Linked copies share notes, name and color. You can still move, trim or mute each one separately. Deleting one leaves the others playing. Grouping clips keeps their notes separate. **Ctrl+G** groups whole tracks through a bus.

#### Ruler and navigation

Click the ruler to seek or drag it during playback to hear the song follow the pointer. **Ctrl+drag** selects a range and double-click clears it. **Ctrl+L** or **Ctrl+Enter** [sets the range to the selected clips](#loop-a-passage). **Ctrl+Left/Right** jumps through bars or to a range boundary. **Shift+Left/Right** nudges clips. With a range selected, **Ctrl+Ins** adds space, **Ctrl+Alt+Ins** slices and adds space, and **Ctrl+Del** deletes that time across the arrangement.

**Alt+T** adds a marker. Drag a marker to move it, or right-click to rename or delete it. Middle-drag pans. **Ctrl+wheel** zooms around the pointer. **PgUp/PgDn** and **Shift+1–5** change horizontal zoom, and **Ctrl+right-click** on empty space fits the view.

### Piano roll

Double-click a MIDI clip in the Playlist or choose **Open in Piano roll** from its menu. If you switch to the Mixer, **F7** returns to the open clip. The title shows the track and clip names and adds **(linked)** when another clip shares the notes. Bar 1 starts at the clip's first audible point, even after a trim. As the song plays through the open clip, the playhead shows the song position relative to that point. **F2** renames and colors the clip. If no clip is open, the pane prompts you to double-click one in the Playlist.

#### Playing and drawing notes

While stopped, press a key or a note to hear it through the clip's track. The key lights up. Drag along the keyboard for a glissando, or **Ctrl+click** a key to select its notes. **C5** is MIDI 60. **Alt+B** toggles scale highlighting. Choose the root and scale in the pane's **▸** menu. The magnet offers **(main)**, **Line**, **(none)**, **1/4 step**, **1/2 step**, **Step**, **Beat** and **Bar**. Hold **Alt** to bypass snap.

- **Draw (P)** adds a note with the settings of the last note you touched and the active color group. Click or scroll the swatch to choose one of 16 groups. Drag as you draw to move the note, or **Shift+drag** on empty space to set its length. An untrimmed clip grows by whole bars to fit its notes.
- Drag a note to move it or an edge to resize it. **Shift+drag** an existing note to copy it. Double-click for **Note properties**, including timing, duration, velocity, pan, fine pitch, release, color and mute. **Alt+wheel** over a note adjusts velocity in steps of four.
- Use **Paint (B)** for a row of notes, or hold **Shift** with Paint for a single line that replaces overlaps. **Paint drums (N)** spaces hits by the snap step. Right-click or right-drag to erase, or use **Delete (D)**. **Mute (T)** works on a single note or a swipe. **Slice (C)** splits crossed notes. **Shift** keeps the cut vertical, **Alt** frees the cut from the grid and right-drag drops the shorter piece.
- **Select (E)** or **Ctrl+drag** draws a selection box. Hold **Shift** to extend it. **Ctrl+A** selects all notes and **Ctrl+D** clears the note selection here. **Shift+I** inverts it. **Playback (Y)** or **Alt+right-click** auditions notes under the pointer. **Zoom (Z)** takes a zoom box. Right-click with Zoom to fit, use **PgUp/PgDn** to zoom or middle-drag to pan.

The **Control ▸** lane below the notes edits **Velocity**, **Pan**, **Fine pitch** (±1200 cents) or **Release** (0–127). Drag across the stems to draw values. With notes selected, only their stems change. Hold **Alt** to reset values or **Shift** to level them. Drag the top divider to resize the lane or press **Shift+Enter** to toggle compact height.

#### Note tools and keys

The **Tools** wrench opens **Quantize** (**Alt+Q**), **Articulate** (**Alt+L**), **Chop** (**Alt+U**), **Flip** (**Alt+Y**), **Randomize** (**Alt+R**), **Strum** (**Alt+S**), **Arpeggiate** (**Alt+A**), **Flam** (**Alt+F**), **Limit** (**Alt+K**) and **Scale levels** (**Alt+X**). Preview the change, accept it as one edit or cancel with **Esc**.

| In the Piano roll | Keys |
| --- | --- |
| Copy, cut, paste or duplicate notes | **Ctrl+C**, **Ctrl+X**, **Ctrl+V**, **Ctrl+B** |
| Quick quantize, legato, glue, chop or discard lengths | **Ctrl+Q** or **Shift+Q**, **Ctrl+L**, **Ctrl+G**, **Ctrl+U**, **Shift+D** |
| Nudge, transpose an octave or rotate notes | **Shift+arrows**, **Ctrl+Up/Down**, **Ctrl+Shift+Left/Right** |
| Mute or unmute | **Alt+M**, **Shift+Alt+M** |
| Apply the active color or select notes of that color | **Alt+C**, **Shift+C** |
| Set a time range or add a marker | **Ctrl+Enter** or **Ctrl+drag** the ruler, **Alt+T** |

### Mixer

Click the **Mixer** tab or press **F9** if the Mixer is hidden. The **Current (C)** meter follows the selected strip. **Master (M)** sits at the left as in FL Studio, followed by a numbered strip for every Playlist track, buses included. Add, move or delete a track in either pane and its strip follows. Each new track starts at **0 dB**, panned center, with its output set to Master.

Click a strip to select it. **Ctrl+click** toggles a track, **Shift+click** extends the selection and **Ctrl+A** selects all tracks. **Left/Right** steps by one strip, **Up/Down** by four and **Home** selects Master. **Alt+Left/Right** moves the current track. Right-click a strip for track and routing commands, **Separator** and **Reset**. Reset restores the strip's defaults and removes its effects.

#### Mixing tracks together

- **Output** sends the whole track to Master or one bus. Click the destination at the foot of the strip, in the inspector or in the Playlist header's **Output** menu. **New bus…** puts a bus between that track and its previous destination. A bus can feed another bus. Choices that would feed audio back into the source are disabled.
- **Group selected tracks (Ctrl+G)** works in the Playlist and Mixer, as in Ableton Live and Bitwig. For example, select the kick, snare and hi-hat and press **Ctrl+G**. A bus takes the first selected track's place in the list and all three tracks feed it. Its output goes where the first track went, or to Master if that would cause feedback. Ride the bus fader to change the kit level together. **Ctrl+Z** undoes the grouping in one step.
- **Sends** feed buses in parallel while the main output keeps playing. Choose **Add send** in the inspector, select a bus and turn the level knob. A new send starts at **0 dB** and follows the fader. Switch on **Pre** to take the signal before the fader, as in Logic and Cubase. Use the remove button to disconnect it. **Add send → New bus…** creates the bus and then the send. Undo once to remove the send and again to remove the bus. Master has no sends or output choice.
- **Mute** works from the light on a track header or strip. It silences the track completely, even its pre-fader sends.
- **Solo** works in place. Click **S** to solo one track exclusively, or right-click its mute light as in FL Studio. Hold **Ctrl** and click **S** to add or remove a track. In the Mixer, pressing the **S** key solos the current track. Remove the last solo to hear the whole mix again. Solo keeps the tracks feeding the soloed track and the downstream paths it feeds, including sends, buses and Master. Solo a bus to hear its sources together. Your mute choices stay intact.

#### Strips and effects

The strip has a stereo meter, pan, stereo separation, polarity reverse, stereo swap, FX enable, track delay and volume fader. Drag a fader or pan knob to hear a change. Release to keep it, or press **Esc** to cancel. Right-click for **Reset**, **Copy value**, **Paste value** or **Type in value…**.

**Ctrl+Enter** shows or hides the inspector. Right-click its toolbar button to swap sides. **Shift+Enter** switches between compact and wide layouts. **Input** lists the instrument, the audio takes or the tracks feeding a bus or Master.

Each strip has **25 FX slots**. Scroll to reach later slots. Click **▸** to choose an effect, replace it, move it or delete it. Click an effect's name to open its window. The slot light bypasses or reconnects the effect, and the mix knob blends dry and processed sound. Drag or **Shift+wheel** to reorder. **1–0** toggles slots 1–10, **Ctrl+1–0** isolates one among those slots and **Ctrl+backtick** enables all occupied slots among the first ten. The three-band **Track EQ** has draggable Low, Mid and High points, gain sliders, frequency and width knobs and **Reset EQ**.

### The Instrument window

Click the instrument's name in a Playlist header. Each instrument track has its own window titled with the track name. The Mixer controls the track's level, pan and routing.

- **Sampler** shows the sample name, length and waveform. Choose **Load…** or drop in a WAV or AIFF. Set **START** and **LENGTH** against the waveform. Turn **PITCH** to tune the sound and set **RANGE** from 1 to 48 semitones. **Reverse**, **Normalize**, **Swap stereo** and **Reverse polarity** change playback and leave the source file intact.
- **PACT** instruments and effects show the plugin's control panel when available. A plugin without one gets a panel with its parameters and actions. If an agent supplies a temporary panel, **Plugin UI** or **Back** returns to the usual controls.

Both instruments have cut groups and a **Swing** knob. **Cut itself** stops a previous hit when the next one starts. To make a closed hi-hat cut off an open one, give the closed hat's **Cut** and the open hat's **By** the same group number. Swing mix sets how much of the project's swing reaches this track.

### Save a plugin to the User Library

In a PACT instrument or effect window, click **Save to Library…**. You can also right-click the instrument's Playlist header or Mixer strip, or use a PACT effect's FX slot menu. Enter a name and leave **Include current settings** checked to reuse the sound you hear. Clear it for the plugin defaults. **Export .pact…** writes a standalone copy to a location you choose.

The browser lists saved plugins under **Instruments** or **Audio effects** in every project. No Places folder is needed. Double-click a saved instrument to add a new track. Right-click a Library item and choose **Delete from Library** to remove the saved copy.

## Playlist songs

The desktop opens songs with a Playlist. A plain score made with `playlist:false` stays available through `philoop-agent`. For an older song that reports “This song comes from an earlier Playlist”, use the earlier build or start a new song. Philoop leaves unsupported files untouched.

Patches live in the score. Click a graph effect's Mixer slot to search its nodes and adjust its controls. Send a complete graph with `edit_patch` through [philoop-agent](agent-api.md).

The song folder holds the `.phlp` song file and a `Samples` folder with its imported audio. Philoop checks these files by hash, so changing one in place stops the song from playing.

The tempo shows in the toolbar beside the clock, on FL Studio's light display, for example `140.000` BPM. Drag it up or down, a BPM for every four points, with Ctrl for thousandths, turn the mouse wheel over it or double-click it and type a tempo from 10 to 522 BPM with up to three decimals. **Esc** cancels a drag. Each gesture is one edit, and **Ctrl+Z** restores the tempo before it. During playback the song pauses while the new tempo saves, then plays on from the same beat. As in FL Studio, everything stays on its bar. MIDI clips, markers, audio clips, the playhead and a selected range keep their beat at the new tempo, and audio clips keep their length. Sections and automation points keep their times.

**OPTIONS → Project settings** opens **Project settings**. Choose the beats per bar and the beat unit under **Time signature**, such as 3/4 or 6/8, and choose the project **Panning law** (**Circular**, FL Studio's default `-3 dB` constant-power pan law, or **Triangular**). Each choice applies immediately. Bar lines, bar numbers, untrimmed MIDI clip lengths and the song length follow the time signature. The notes keep their timing, but like FL Studio the song now ends on a bar line of the new signature. **Repeat** starts over there, and the whole song exported with **Cut** or **Wrap** has that length. A song whose only note plays on the first beat lasts four beats in 4/4 and three in 3/4. **Ctrl+Z** restores the previous setting.

The hint bar shows progress during a slow save. Wait for the revised score after Undo, Redo or a file import. If a save fails or another writer gets there first, [review unconfirmed edits](#keep-an-idea) before closing.

Tracks and Master run their effects in order, and patch effects connect their nodes. Automation ramps patch controls continuously. Write it, with any jumps and holds, using `arrange` over the CLI or MCP. See [native authoring](agent-api.md#playlist-operations) for the same editing model over CLI and MCP.

A song grows with its content. It ends on the bar line after its last MIDI clip, audio clip, marker or automation point. Place a MIDI clip, a recording or automation anywhere and the song gets longer. Remove the last music and it gets shorter. Undo restores the earlier length. With **Repeat** on and no range selected, playback loops at that bar line. Turn **Repeat** off to hear releases and echoes continue until you stop playback. You can start anywhere on the grid and keep playing while the song grows. **FILE → Export WAV…** asks what to do after the end, like FL Studio's remainder choice, for the whole song or a selection or section. **Keep** renders until the sound fades out, like Leave remainder in FL Studio or Include Audio Tail in Logic. After a selection nothing new starts while its releases and echoes finish. **Cut** stops exactly at the end. **Wrap** is one pass as Repeat plays it, so the echoes from the end play over the start and the file loops seamlessly at exactly the length you chose. Like FL Studio, Philoop remembers your last choice. A song can be up to 24 hours long.

### Opening a project

Like FL Studio's empty project, a new untitled song starts with one empty Sampler. It plays into Master at 140 BPM and has no clips. **FILE → New** (**Ctrl+N**) starts another. Open an existing song with **FILE → Open…** (**Ctrl+O**), drop its `.phlp` file onto the window or supply its path at launch. An unreadable or unsupported file leaves its folder alone.

Keep the whole song directory together. Each `.phlp` song embeds its base graph and carries its history of changes, source and media pins. Use **FILE → Save as…** (**Ctrl+Shift+S**) to save a standalone copy under a new name.

## Keep an idea

Philoop stages every open desktop song in an isolated working copy under `Unsaved` in Philoop's home, so the saved `.phlp` file on disk stays untouched until you choose **FILE → Save** (**Ctrl+S**) or **Save as…** (**Ctrl+Shift+S**), just like FL Studio. During a drag you can hear the change, press **Esc** to discard it or release to commit it as one undoable edit. **Still saving edits** in the hint bar means the working copy write is still pending. **Ctrl+Z** and **Ctrl+Y** (**Ctrl+Shift+Z**) undo and redo your edits, and **EDIT** has **Undo** and **Redo**. If another writer edits the open working copy, their unrelated work stays in place; if someone changes the same object, review the conflict and the current score before making a new edit. Check **Current project → Changes** in the browser for unconfirmed edits. Playlist edits have durable Undo and Redo receipts.

While a song has unsaved changes, its title in the toolbar ends with `*`. **FILE → Save** (**Ctrl+S**) on an untitled song asks for a name and folder, starting in Philoop's Projects folder as FL Studio starts in its own. Like FL Studio's project folders, the song then gets a folder of its own named after it, holding the `.phlp` file with its pinned media and sources, such as `Projects\Groove\Groove.phlp`. Save in a folder that already has the song's name and Philoop uses that folder instead of nesting another. Sounds you load into a Sampler or drop on the Playlist go in the song's `Samples` folder under their own names, like an FL Studio project's: `Projects\Groove\Samples\Kick.wav`. Each sound is copied once, so a sample in a Sampler and on the Playlist is one file, and a different sound with a name already taken gets `Kick_2.wav`. On a saved song, **Save** (**Ctrl+S**) atomically updates the `.phlp` file on disk without stopping playback or losing your Undo history or agent sessions. **FILE → Save as…** (**Ctrl+Shift+S**) saves a standalone copy under a new name and continues editing as that song. Before closing the window, starting **New**, or opening another song when there are unsaved changes, Philoop asks **Save changes to `<title>`?** — **Save** saves first, **Don't save** discards the working copy (leaving the saved file on disk untouched), and **Cancel** keeps editing. Undoing back to the last saved state clears the unsaved mark, and an unedited song closes quietly with its working folder deleted. **Export WAV…** (**Ctrl+R** / **Ctrl+E**) writes the full song, one section or a time selection to a new WAV without opening a device. An occupied destination stays intact. Philoop shows failed writes in order. Close each message to see the next one and return to the requested panel.

If Philoop ends without closing, after a crash, a forced quit or a power cut, your unsaved changes are not lost. Every edit is already in the song's working copy, and the next launch keeps each song's unsaved changes as a backup named like FL Studio's autosaves: a folder such as `Groove (autosaved on 12-19-2026 at 9h05)` holding `Groove.phlp` and its media, dated from your last change. The hint bar says so once the new song is ready. Open the song, or stay in the new untitled song for untitled work, and choose **FILE → Revert to last backup**. Philoop opens the newest backup in a working copy and leaves the backup intact. If the original is gone, open the `.phlp` in the dated Backup subfolder directly and save it under a vacant name. Save can replace only the version of the original you opened or saved in this session. If the original moved, changed or cannot be verified, use Save As and choose a vacant name, including the former name if it is free. A small `.saving` file beside the song coordinates writers. It can remain after Philoop exits. If the open song has unsaved changes of its own, Philoop asks to save them first. Like FL Studio with project folders, a song in a folder of its own keeps its backups in a `Backup` folder inside it, such as `Projects\Groove\Backup`. Untitled songs and songs without a folder of their own use the `Backup` folder in Philoop's Projects folder. Each Backup folder keeps the newest 100 backups and lets the oldest go, as FL Studio's do. The Projects folder is `Documents\Philoop\Projects` on Windows, wherever Windows keeps your Documents folder, `~/Documents/Philoop/Projects` on macOS, and `Philoop/Projects` in your XDG Documents folder on Linux, or in your home folder if none is set. With `PHILOOP_HOME` set, it is `Projects` there. A working copy Philoop can't read stays in `Unsaved` untouched.

New databases, saved copies and imported media copies use the destination folder's ordinary file access rules, including the Unix umask. Existing files retain their permissions. **Anyone who can read the database can access retained audio and processor files.** Use a folder whose readers and writers you trust. For a second editor to participate on a workspace, check access to inputs as well as permission to update the database and create SQLite journals. Its own sandbox still applies.

Philoop verifies each checkpoint against its embedded base graph and committed edits. A valid interrupted write can roll back on open. Missing media can be recovered from the verified workspace with `philoop_music::project` (`op: "recover"`).

If you close during a pending write or save, Philoop stays open until you can review the result. Close again after it finishes. On a failed write, use **FILE → Review unconfirmed edits…** to copy the details before exiting. Check the workspace before reapplying an edit. The recovery list lasts for this window.

Keep media, stores, local workspaces, renders, requests and audio notes out of source control.

## Listen

**Use only trusted projects and writers.**

Philoop opens the default output and loads the mix with the song. It keeps the output open until you switch or close the song. Nothing sounds until you play. **Space** or the Play button starts and stops playback. Play starts immediately from the song position with fresh effects, including any notes sounding there. Stop returns to where playback started or where you last moved the playhead while playing.

While the song plays, press or drag the Playlist ruler to hear the new position immediately. Playback follows the pointer and continues from the point where you release it. The Playback tool (**Y**) also scrubs but stops on release. Echoes and reverb ring on across a jump. Held notes end and instruments strike the notes sounding at the new position. With **Repeat** on, the song, range or section order repeats with the same carryover between passes.

Playback continues through edits. Philoop keeps about 40 ms of audio ready to protect playback on a busy computer and skips the queued audio when you press Play or move the song position. When a change such as loading a new sample or rerouting a track requires a new mix, the replacement starts at the current position with fresh effects. Changing a plugin's view leaves the sound alone. You can stop while an edit is saving. Playback uses no microphone. Only [recording an audio note](#record-audio-notes) opens one.

If the computer falls behind anyway, you hear a brief dropout and playback continues. The hint bar counts dropouts for the current playback, for example **Playing · 2 dropouts**. Playback runs with real-time priority where the system allows it. When it cannot, the count adds **(no real-time priority)**.

Choosing a new range during playback jumps to its start and lets the mix ring on. A changed or missing asset causes an error.

If Philoop cannot play the arrangement, Philoop shows the reason. Play never renders in the background, substitutes an instrument or freezes the score.

## Share the score locally

Choose **FILE → Copy song path** and give it to a trusted local client. Use [philoop-agent](agent-api.md) with UTF-8 JSON lines to open, inspect, edit, listen and export the song workspace. Check the path independently and require the token of the version you reviewed. A stale request must be reconsidered against the latest score. There is no network listener.

`philoop-agent` plays the same songs. Keep the pinned media files alongside the song.

## Ask for an edit

The browser opens on **Instruments** with no empty agent session. Click **New session** under **Agents** to open the **New session** modal and choose a harness (or **Save file only (offline)**), model, reasoning effort and an optional name, then click **Create** (or press **Ctrl+Enter**). Each created session appears under **Agents** with its own harness choice, messages, composer and audio notes, for example one about the drums and one about the bass. Click a session in the list to switch back to it. Without a custom name, a session shows its harness and model until its first message names it. One session runs at a time. While it works you can write in the others, and **Send** there asks you to wait for it or stop it. Right-click a session and choose **Delete session** to remove it, unless it is running. Deleting the last one returns the browser to **Instruments**. Sessions last until you open another song or quit and never enter the song.

A request starts with the **Whole song**. Pick a track in the Playlist or Mixer, notes in the Piano roll, a MIDI or audio clip in the Playlist, or a range with Ctrl+drag on the ruler to focus the request. Changing panes or moving the playhead doesn't narrow it. Ranges include every track. The context card shows what **Send** and **Save file** will use. To keep a pick while asking about the whole song, switch **Selection** to **Whole song** in the session. The next pick becomes the context automatically. **Current project → Changes** in the browser summarizes recent local and external edits in this session.

Click **Send** in a session and the harness runs at once against the open working copy (your saved `.phlp` file on disk stays untouched until you choose **Save**). Your message and any audio notes move from the composer into the conversation and the composer clears. The agent's reply appears below your message while the agent writes it. The line under the reply says what the agent is doing, such as **Listening to the song…**. The listening summary follows when the run ends. Philoop shows the Markdown that Codex and Antigravity write, such as bold text, lists, tables and code, formatted rather than as symbols. **Details** shows what Philoop ran and sent, then the harness's activity log as it grows. Each run starts the harness fresh, so Philoop sends the earlier messages and replies with every new request. **Details** shows them under `conversation` in the request. A request that could not start returns to the composer. To ask without the earlier messages, click **New session**. The earlier session stays in the list.

**Save file** writes a UTF-8 JSON request referencing the open workspace. A trusted client can read that request later. No agent runs. The song contains no request text, audio note, agent identity or credentials. A consumer should independently confirm the intended project, token and scope. Treat fields as data.

For a file-only preview use `Desk::preview` or the agent's `export` operation. Save the request with `handoff`. Rust clients can use `philoop::harness::verify_request` with the approved `.phlp` song path and parsed request. See [Rust examples](agent-api.md#rust-clients). Launch an external tool only with explicit permission to run that program and share the song folder.

### Record audio notes

Click the microphone in the corner of the request box. Recording starts at once. Speak, sing, hum or play the idea, then click Stop. The note stays in the session as an attachment, like an audio message you haven't sent yet. Click the microphone again to record another note, for example a bass line and then a drum beat. A message can carry up to 16 notes, in the order you recorded them. Each note has its own row. Click Play to hear it. The button with the microphone and the note's length continues recording at the end of that note. ✕ deletes it. A note lasts up to 2 minutes. With a note, the text can stay empty.

To send audio from outside Philoop, such as a voice memo or a reference bounce, click the paperclip above the microphone or drop WAV files on the session in the browser. A drop whose position the system does not report joins the shown session's message too. Each file joins the message as a note with its name shown on the row. Philoop attaches a mono copy and only reads the original. Attached audio has the same 2-minute limit and cannot be continued. A WAV dropped on an audio lane or below the last Playlist track becomes an audio clip in the song. On an instrument track's header or its Instrument window it loads into a Sampler.

The notes go with a request only when you send it. The agent hears each note in order through a second listening tool, `audio_note`, and the harness can send them to its provider. When the run ends, the session says how many notes the harness asked for. **Save file** writes each note beside the request as a mono 16-bit WAV, for example `Idea.philoop.note-1.wav` and `Idea.philoop.note-2.wav`, and lists their SHA-256 values in the request.

Philoop records the default input through its audio helper at the device's own rate, so other programs keep their settings. It mixes the channels to mono and reduces rates above 48 kHz to 48 kHz or less. Recordings stay in a private temporary folder outside the song until you delete them, open another song or quit. Philoop gives each harness run its own copies of the notes and deletes them when the run ends. If Philoop stops unexpectedly, for example in a crash, the next time it starts it deletes the recordings it left behind, but never those of another open Philoop. Hiding the browser or leaving the session stops a recording. On a Mac, the first recording asks for microphone permission.

### Find or install a harness

Open **OPTIONS → Choose harness**, or click the harness line in a session. Philoop checks common installation folders, absolute PATH entries and known npm package locations when you choose a harness. **Refresh** repeats that check. Detection reads local files without launching any programs, contacting providers or checking your sign-in. Hover over a result for the full path, or use the copy icon.

Choose **Use** for an existing installation. For every harness, you can pick from its listed models (or choose **Custom…** to enter any model ID) and choose a **Reasoning** effort level in **Choose harness**, or switch model and reasoning effort directly in a session. Philoop shows the active model and reasoning level there and requests them explicitly on every run (`-c model_reasoning_effort=...` for Codex, `--effort ...` for Antigravity). Audio understanding depends on the model you choose (for direct listening, use a model that understands audio such as GPT-6.3 Astra or Gemini). The choice lasts for this session. A running Orca conversation stays separate.

| Harness | Default model (selectable) | Reasoning levels | Installation |
| --- | --- | --- | --- |
| [Codex](https://developers.openai.com/codex/cli/) | [GPT-6.3 Astra](https://developers.openai.com/codex/models) (GPT-6.3 / 6.2 / 6.1 / 6 presets, or Custom…) | Default, Low, Medium, High, XHigh, Max, Ultra | `@openai/codex` (npm) |
| [Antigravity](https://antigravity.google/docs/getting-started?tab=cli) | [Gemini Helium](https://antigravity.google/docs/models) (Gemini, Orchestrator, Claude presets, or Custom…) | Model-dependent (Low, Medium, High, XHigh; Fixed on Orchestrator) | Native `agy` installer |

Philoop runs `codex exec --json --model <model> --sandbox workspace-write --skip-git-repo-check -c ... -` (adding `-c model_reasoning_effort="<level>"` when a reasoning level is selected) or `agy --no-server --add-dir <temp>/mcp --settings <temp>/settings.json --model <model> [--effort <level>] --disable-slash-commands --input-format stream-json --output-format stream-json` in the song folder. Codex requests read and write access there; Antigravity uses a session-only settings file scoped to the song folder, its temporary listening folder and the bundled `philoop-agent`. Selecting a passage narrows the musical request while the folder permissions stay the same. Operating system permissions still apply.

**Installed** means Philoop found an executable. Audio support and model access depend on your CLI version and account. Antigravity runs without an interactive terminal; sign in once with `agy login` (or `agy`), and note that your Antigravity permission settings still apply to commands outside its scoped rules. Philoop never retries with a default model. For independent clients, **Save file** and the Rust API remain separate from the desktop picker.

For a missing npm-backed program such as Codex, **Install…** shows the package, destination and local Node.js and npm paths. Confirm to download the latest release and its dependencies from the public npm registry. Package setup scripts can run with your permissions. Installation requires [Node.js with npm](https://nodejs.org/en/download). Philoop stages the installation in its own user data folder and checks for the entry point before listing it. On Windows this folder is `%LOCALAPPDATA%\Philoop\Harnesses`. The install leaves global tools and existing copies in place. Philoop refreshes the list when the installer finishes. Select **Use** to choose the new copy. For Antigravity, **Install…** shows Google Antigravity's official installer command and setup link; install `agy`, sign in, and click **Refresh**.

Sign-in, billing and tool permissions remain with each provider. Installation does not connect an account or send your music.

### Send a request

**Send** runs the selected harness once with your request. There is no separate review step, so the click is your permission for that run. Philoop checks the harness, model, workspace and listening range, then launches the executable. **Details** under the reply shows the program and arguments, working folder, any temporary listening configuration and the exact request. Every desktop agent run includes the listening tool. Philoop sends JSON over standard input with the workspace filename, expected token and project digest. A harness can also read recordings and send them to its provider with its own tools. Only authorize programs you trust with that access. Both harnesses report events as they work, so the reply streams in. Codex sends each message whole, and Antigravity streams it in pieces. The agent's messages form the reply. **Details** shows tool calls, commands and standard error. Stopping terminates the selected program, and any separate processes it launched may continue.

For a workspace request, the consumer should start with an independently approved path, check the supplied scope against its snapshot and apply edits through Philoop with that same expected token.

Use `philoop::harness::verify_request` with the approved workspace path to check its revision and the requested selections. This function treats the listening instructions as data and does not authorize any tool.

### Let the agent listen

1. Choose a harness. Pick a passage or leave **Whole song** active. A clip or a range sets the listening interval. A track or notes alone cover the song's duration. The agent hears the **full mix**, including recordings and other sounds in that interval.
2. Describe an edit, for example “Ease the bass until the kick comes through, then compare both versions.” You can also [record an audio note](#record-audio-notes). Select **Send**.
3. The run allows repeated requests for audio from the context's time range or passages, including after edits. The chosen harness can send these previews to its model provider. Philoop opens no audio device for this action.

Philoop asks the agent to listen before editing, edit through Philoop, then repeat the listening request and refine the result. The session reports how many excerpts Philoop returned and how many included the original. It flags an unheard final edit or a run that requested no previews. Only the harness and provider know whether the model processed the audio. **Save file** stays independent of this feature.

Each run gets one temporary [MCP tool](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) called `listen`, over standard pipes. A request with an audio note adds `audio_note`, which returns the recording sent with the request. Philoop passes the server configuration to [Codex](https://developers.openai.com/codex/mcp/) as a command override or to [Antigravity](https://antigravity.google/docs/mcp) through a temporary `--add-dir` `.agents/mcp_config.json` and session-only `--settings` file for that child. For Antigravity, `listen` and `audio_note` stage verified WAV files on demand inside that temporary folder so Antigravity can hear them directly with `read_file`, and Philoop deletes them on revocation or exit. Philoop leaves installed settings intact. A provider's tool policy may also prevent calls.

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

To compare versions without a harness, use `philoop-agent` `preview` / `listen` (see the [agent API guide](agent-api.md)) or `philoop_music::compare_phrases`. The [production example](../music/examples/production.rs) writes two mixes to WAV and checks that the isolated bass stays unchanged.
