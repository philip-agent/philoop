# Pack and adjust a mixer bank

`prepare_mix` takes expected, a new WAV path in out and an optional region. It prepares pre-fader stereo pairs for backing and the named tracks. The result includes path, SHA-256, sample rate, absolute start and stop, routing signature, controls and a stereo Airlathe graph. Each stem is prepared independently. Memory and preparation cost grow with the number and length of stems. Use a short region first.

With the bank object and expected token, `mix_route` maps project visits into bank offsets. `mix_sync` returns current controls and graph if the sources, routing and input hashes still match. Reprepare after a non-fader change. For a temporary adjustment give a complete map of gain, pan, mute and solo rows to `mix_graph`. Keep every channel pair in its original slot. Use the returned graph with the bank as Airlathe backing. Queue a replacement with the desired fade in a running Airlathe session, then check the applied frame and monitor. A queued command alone cannot prove playback.

For direct control without packing a bank use [session audition](session.md). Neither temporary workflow changes the saved score.
