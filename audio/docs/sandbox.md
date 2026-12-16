# Preview a project in an isolated container

Start from a trusted checkout and executable search path. Use `philoop-render inspect PROJECT` before opening inputs. Keep each download in its own directory. Use `philoop-render sandbox` for an ephemeral preview. Treat returned samples as untrusted. Check levels before listening.

## Prepare a trusted image

Use a current Linux Docker Engine with [cgroup v1 or v2](https://docs.docker.com/engine/containers/runmetrics/), private cgroup namespaces, the default syscall filter and memory and PID controls. Docker Desktop must be running Linux containers on Windows. The wrapper connects through the local default Docker socket or Windows named pipe. It ignores remote contexts, proxy configuration and user-supplied Docker options.

Build the image from a clean, trusted Philoop checkout. The [build recipe](../sandbox/Dockerfile) installs both headless Rust executables under `/opt/philoop/bin`. Rebuild older images before using them with the current launcher. The guest checks confinement before reading input. The [context filter](../sandbox/Dockerfile.dockerignore) selects the package and native build inputs. Building can download base images, packages and Rust dependencies. Do this separately from evaluating any downloaded projects.

Some Docker clients still traverse ignored directories while preparing the build. If you have local projects or a render cache in your checkout, use a separate clean checkout or copy only the files listed in the context filter plus both files in `audio/sandbox/` into an empty build directory, preserving their relative paths. Run these commands from the Philoop root.

~~~sh
docker build -f audio/sandbox/Dockerfile -t philoop-sandbox:local .
docker image inspect --format '{{.Id}}' philoop-sandbox:local
~~~

Return to `audio/` in the trusted Philoop checkout for the preview. The minimal build directory omits the example project. Set `PHILOOP_SANDBOX_IMAGE` to the complete local image ID, including the `sha256:` prefix. On PowerShell you can capture it directly.

~~~powershell
$env:PHILOOP_SANDBOX_IMAGE = docker image inspect --format '{{.Id}}' philoop-sandbox:local
..\target\release\philoop-render.exe sandbox examples/native.json --start 0 --stop 24000 --wav clip.wav
~~~

Rebuild the image when updating the engine or dependencies. Review the new image and pin its ID in trusted operator settings. A tag can change. Runtime invocation passes [`--pull=never`](https://docs.docker.com/reference/cli/docker/container/run/#pull) and will fail if Docker or the selected image is unavailable. Philoop never starts the daemon or retries as a trusted render.

## Boundaries

* The [Rust reader](../src/batch/intake.rs) parses JSON and reads declared dependencies for the requested targets. Inspection and sandbox reads require a filesystem that reports stable file identifiers so the reader can verify which file it opened. Unused nodes and project metadata are excluded from the packet. The guest sees **every** dependency in that packet, including assets for other requested targets. Never place secrets in the input tree. Use a stable, local directory without concurrent modifications. Linked files, symlinks, junctions, reparse points and special files are rejected. Use paths without links in any parent directory, including for inspection and an explicit input root. If starting from a trusted snapshot containing hard links, use `checkout` to create editable copies first.
* Approved processor stages (`--authorize PROJECT_DIGEST`), sample, mix and patch nodes are supported. Projects declaring external plugin nodes are refused. The container receives an input stream. It has no host directory mounts, credentials supplied by Philoop, audio devices or Docker socket. Its [network namespace](https://docs.docker.com/engine/network/drivers/none/) has only loopback. The root filesystem is read-only, with temporary work files in a size-limited memory filesystem.
* The worker runs under UID and GID 65534 with dropped capabilities, no new privileges and [seccomp filtering](https://docs.docker.com/engine/security/seccomp/). At startup it checks the identity, active restrictions, filesystem, network interfaces and [resource limits](https://docs.docker.com/engine/containers/resource_constraints/). The process limit is 64, the CPU quota is two cores and swap cannot increase the configured memory budget. Missing controls, including unavailable swap accounting, cause the preview to fail. Defaults are 2,048 MiB and 120 seconds per invocation. Input staging happens before the execution timeout. An independent in-container timer and automatic removal limit abandoned jobs. A daemon failure may require operator cleanup.
* The request header and project JSON each have a 16 MiB limit. Up to 4,096 declared files totaling 256 MiB can be sent. Output is bounded at 128 MiB across targets and 256 channels per target. Shorter preview windows can reduce output size. Some processors still compute the entire timeline. Temporary files and processor memory also consume the container's memory allowance.
* The parent accepts a fixed binary header, bounded channel counts and exactly the requested number of finite little-endian float32 samples per target. It recomputes statistics and records the selected image and source hashes. It discards guest logs and never imports guest code, pickles, manifests or serialized plugin state. A malicious processor can return misleading or loud audio.
* The operator trusts the local Docker service, container image, CLI, host installation and kernel. Access to [Docker's control socket](https://docs.docker.com/engine/security/#docker-daemon-attack-surface) is privileged. A container shares the Linux kernel and cannot guarantee isolation against every vulnerability or resource attack. Use a separate disposable VM for higher-risk material. An external agent with independent host tools must also obey your trust policy.

Run `cargo test --locked --lib sandbox` to exercise trusted protocol fixtures, native guest rendering, resource checks and failure handling without a daemon. For an end-to-end test run the sandbox command above against a separately approved image. Registered Rust callbacks are unavailable inside the container.
