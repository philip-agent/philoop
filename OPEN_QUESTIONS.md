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

A musician selects one chord in the last of eight placements of a shared pattern, opens the controls and asks the agent to soften “this.”

- Which controls, graph and source should appear for a note, a clip, several instruments or the full mix?
- What should the agent understand “this” to mean? How much surrounding music should it hear, and how should it show what its edit will affect?
- If the musician changes selection while the agent works, which context should the agent retain or follow?

Editing the shared pattern changes every placement. A local variation requires a clone. The open question is how both editors recognize and communicate the intended scope.

## How should simultaneous work feel?

The musician is playing a loop and riding a fader. The agent is trying another bass sound in the same passage. Both can edit the project without per-action approval.

- Can the agent audition alternatives independently while the musician keeps listening? When does an alternative become audible in the shared mix?
- Can the musician follow the agent’s edits or keep a different page and playhead in view?
- If both change the same control, how should Philoop preserve their work and resolve the conflict?
- What happens to partial edits when the musician stops the agent? Should Undo reverse one change, a musical gesture or the entire request? How can it preserve intervening human edits?
