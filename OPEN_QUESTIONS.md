# Philoop open design questions

The examples describe the proposed editor. Use the [five principles](PHILOSOPHY.md) to judge possible answers.

## How much of a program should appear in the editor?

An agent composes a bass line and designs a synth to play it. The musician likes the sound and wants to move one note, adjust the attack and bypass just the distortion.

**Design decisions**

The agent should write ordinary editable bass notes in a Level 2 pattern, timing them to the kick. It should place the pattern on the Level 1 Playlist so it lines up with the drums. The musician’s edits stay in the pattern. Even if the agent used an algorithm to compose the line, the pattern needs no automatic regeneration, persistent link or Level 5 program.

The agent should tailor the Level 3 panel to each instrument it creates, choosing a small set of useful controls to show by default. The musician should be able to expand the panel to see all other adjustable parameters and pin the ones they want.

As they work, the musician should also be able to ask the agent in plain language to reveal another parameter or add a new control. For example, “Give me a knob for how quickly the bass fades out after I release a key.”

The Level 4 project graph should show one **Bass Synth** node. The musician should be able to expand it in place to bypass just **Distortion** or open that stage to inspect and edit parts such as input gain, waveshaping and output gain.

Each stage should expand as far as possible, with no arbitrary nesting limit. The musician should be able to collapse any group to keep large projects manageable. The source should remain accessible at Level 5.

**Deferred.** Keep Level 4 simple for now. If the graph is redesigned, revisit how a musician traces a Level 3 control through the graph to shared Level 5 source code.

The aim is to preserve the agent’s freedom to invent and the musician’s ability to take over. A generator that supplies only audio already has a place in the Playlist as an audio clip.

## What does the current selection mean to the musician and the agent?

A musician selects one chord in the last of eight placements of a shared four-bar bass pattern, opens the controls and asks the agent to soften “this.”

**Design decisions**

The musician should edit velocity, pan and other individual note properties in the Level 2 piano roll. Level 3 should show the controls for the instrument playing those notes, here the **Bass Synth**.

The selection determines what the agent should change. In this example, the agent should make the eighth placement unique before softening just the selected chord. The other seven placements keep sharing the original pattern. If the musician selects all the chords in the shared pattern itself in Level 2, the agent should edit that pattern in place across all eight placements.

The agent should decide how much surrounding music to inspect and hear. It can listen to the full mix to judge how the chord fits while keeping the edit within the selection.

The agent should keep the selection that came with the request. If the musician switches to the drums, the agent keeps working on the selected bass chord.

The musician and the agent should each work on an independent take of the same established version of the song (**main**). Both takes propose changes to main. Neither edits it directly.

**Intelligent comping** means listening to the takes together and choosing what to keep or adapt. It should resolve both conflicting edits, such as moving the same kick to different beats, and musical clashes, such as a bass line that no longer fits the new chords. The musician can delegate comping to the agent and still has the final say over what becomes the next version of the song.

## How should simultaneous work feel?

The musician is playing a loop and riding a fader. The agent is trying another bass sound in the same passage. Both can edit the project without per-action approval.

**Design decisions**

The agent should be able to audition bass sounds in its own take without interrupting the musician’s loop. The musician can switch to the agent’s workspace at any time to see and hear each edit as it happens, then switch back while the agent keeps working. Listening to the take leaves the established song unchanged.

**Follow Agent** should be on by default when the musician enters the agent’s workspace. The view follows the agent’s page, edits and playhead. Navigating elsewhere pauses following without interrupting the agent. The musician can click **Follow Agent** to resume.

If both change the same control, each take should keep its own setting. Intelligent comping should flag the conflict. The musician can choose a setting by ear or delegate that choice to the agent.

Stopping the agent should preserve its unfinished take. The musician can inspect it, continue editing it by hand or ask the agent to resume later.

Each take should have its own Undo and Redo history. The agent can submit many edits in one tool call, and each musical edit should remain individually reversible. For example, **Ctrl+Z** in the agent’s take should undo just the last EQ adjustment, leaving earlier adjustments and the musician’s own take intact.

How to group and display long edit histories is still open to experimentation.
