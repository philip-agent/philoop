# Roomful next steps

Start with the [phrase preview and edit request](README.md). Run `cargo test --release --locked` before changing the bridge. See [integration and verification](SESSION.md) for toolchain setup.

1. Try handing the same local request to two coding harnesses in separate trusted workspaces, with the musician's permission. Check whether each can identify the intended region and return an editable alternative without the original conversation. Change the project between attempts and verify the stale request is noticed.
2. Ask a musician to compare the original and the proposed edit. If switching between previews gets in the way, add a direct comparison action. Preserve both versions and leave the choice to the listener.
3. Keep new musical operations in Endpin. When a public capability is missing, add a synthetic regression to `endpin/core` and implement the operation there. Check its audible result or frame mapping in both clients.
