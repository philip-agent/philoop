# Philoop open design questions

The examples describe the proposed editor. Use the [five principles](PHILOSOPHY.md) to judge possible answers.

## How much of a program should appear in the editor?

An agent writes one program that generates a bass line, synthesizes the sound and processes it. The musician likes the sound and wants to move one note, adjust the attack and bypass just the distortion.

**Design decision.** The Level 4 project graph should show one **Bass Synth** node. The musician should be able to expand it in place to inspect and edit its stages, for example to bypass just the distortion. Collapsing the synth keeps large projects manageable.

**Still open**

- What should the program expose as editable notes, controls and graph nodes? What can reasonably stay inside the Level 5 source?
- How can a musician trace a control to its implementation when several operations share one block of code?
- If the musician edits a generated note and later changes the generation rule, how should Philoop reconcile the two edits?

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
