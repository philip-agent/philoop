# Preview a project in an isolated container

Use `airlathe.inspect_project(project)` to review a downloaded score first. A score can declare Python programs and files. Keep the download in its own directory with only the inputs you intend to disclose to its code. Start Airlathe from a trusted checkout or installation with a trusted executable search path. The Python interface also requires a trusted interpreter environment. Never start the interpreter inside a downloaded project or add that directory to `PYTHONPATH`.

The standalone Rust CLI and `airlathe.sandbox` use the same [Rust controller](../core/src/batch/sandbox.rs) to run the requested graph in a disposable Linux container. The CLI returns metadata and can export a WAV. The Python interface returns an in-memory [Preview](incremental.md) containing selected float32 audio signals. Its host-side code has no path to the persistent render store. You can inspect the arrays, measure them and explicitly export a WAV. Treat all output as untrusted. Isolate audio levels before listening or connecting to a device.

## Prepare a trusted image

Use a current Linux Docker Engine with [cgroup v1 or v2](https://docs.docker.com/engine/containers/runmetrics/), private cgroup namespaces, the default syscall filter and memory and PID controls. Docker Desktop must be running Linux containers on Windows. The wrapper connects through the local default Docker socket or Windows named pipe. It ignores remote contexts, proxy configuration and user-supplied Docker options.

Build the image from a clean, trusted Airlathe checkout. The [build recipe](../sandbox/Dockerfile) installs the headless Rust library, both executables, Python and NumPy. The [Rust guest](../core/src/batch/sandbox_guest.rs) checks confinement before reading the packet. It starts an isolated Python interpreter only when the selected graph includes a Python processor. Native graphs run entirely in Rust. The [context filter](../sandbox/Dockerfile.dockerignore) selects the package and native build inputs. Building can download base images, packages and Rust dependencies. Do this separately from evaluating any downloaded projects.

Some Docker clients still traverse ignored directories while preparing the build. If you have local projects or a render cache in your checkout, use a separate clean checkout or copy only the files listed in the context filter plus both files in `sandbox/` into an empty build directory, preserving their relative paths. Run these commands there.

~~~sh
docker build -f sandbox/Dockerfile -t airlathe-sandbox:local .
docker image inspect --format '{{.Id}}' airlathe-sandbox:local
~~~

Return to the root of the trusted Airlathe checkout for the preview. The minimal build directory omits the example project. Set `AIRLATHE_SANDBOX_IMAGE` to the complete local image ID, including the `sha256:` prefix. On PowerShell you can capture it directly.

~~~powershell
$env:AIRLATHE_SANDBOX_IMAGE = docker image inspect --format '{{.Id}}' airlathe-sandbox:local
.\core\target\release\airlathe.exe sandbox examples/pulse/project.json --start 0 --stop 24000 --wav clip.wav
~~~

Rebuild the image when switching from the older Python container entry point or updating the engine or dependencies. Review the new image and pin its ID in trusted operator settings. A tag can change. Runtime invocation passes [`--pull=never`](https://docs.docker.com/reference/cli/docker/container/run/#pull) and will fail if Docker or the selected image is unavailable. Airlathe never starts the daemon or retries as a trusted render.

## Use the Python interface

~~~python
import airlathe as ep

path = "examples/pulse/project.json"
print(ep.inspect_project(path))
clip = ep.sandbox(path, start=0, stop=24000, targets=["echo"])
print(clip.manifest["image"], clip.manifest["stats"])
print(clip.audio("echo").shape)
clip.export("excerpt.wav")
~~~

Pass `image=` to select a pinned ID directly. `ep.run(path, policy="sandboxed")` uses the same backend. Omit both frame bounds for a full-length preview. For a dictionary with file dependencies, pass a dedicated `root=` directory. For a JSON path its parent is the default root. Use the environment's normal `render`, `preview` and `probe` interfaces only for trusted code. Those interfaces can run processors or plugin binaries with host permissions.

## Boundaries

* The [Rust reader](../core/src/batch/intake.rs) parses JSON and reads declared dependencies for the requested targets. Inspection and sandbox reads require a filesystem that reports stable file identifiers so the reader can verify which file it opened. Unused nodes and project metadata are excluded from the packet. A script can read **every** dependency in that packet, including assets for other requested targets. Never place secrets in the input tree. Use a stable, local directory without concurrent modifications. Linked files, symlinks, junctions, reparse points and special files are rejected. Use paths without links in any parent directory, including for inspection and an explicit input root. If starting from a trusted snapshot containing hard links, use `checkout` to create editable copies first.
* Python, sample, mix and patch nodes are supported. Projects declaring external plugin nodes are refused. The container receives an input stream. It has no host directory mounts, credentials supplied by Airlathe, audio devices or Docker socket. Its [network namespace](https://docs.docker.com/engine/network/drivers/none/) has only loopback. The root filesystem is read-only, with temporary work files in a size-limited memory filesystem.
* The worker runs under UID and GID 65534 with dropped capabilities, no new privileges and [seccomp filtering](https://docs.docker.com/engine/security/seccomp/). At startup it checks the identity, active restrictions, filesystem, network interfaces and [resource limits](https://docs.docker.com/engine/containers/resource_constraints/). The process limit is 64, the CPU quota is two cores and swap cannot increase the configured memory budget. Missing controls, including unavailable swap accounting, cause the preview to fail. Defaults are 2,048 MiB and 120 seconds per invocation. Input staging happens before the execution timeout. An independent in-container timer and automatic removal limit abandoned jobs. A daemon failure may require operator cleanup.
* The request header and project JSON each have a 16 MiB limit. Up to 4,096 declared files totaling 256 MiB can be sent. Output is bounded at 128 MiB across targets and 256 channels per target. Shorter preview windows can reduce output size. Some processors still compute the entire timeline. Temporary files and processor memory also consume the container's memory allowance.
* The parent accepts a fixed binary header, bounded channel counts and exactly the requested number of finite little-endian float32 samples per target. It recomputes statistics and records the selected image and source hashes. It discards guest logs and never imports guest code, pickles, manifests or serialized plugin state. A malicious processor can return misleading or loud audio.
* The operator trusts the local Docker service, container image, CLI, host installation and kernel. Access to [Docker's control socket](https://docs.docker.com/engine/security/#docker-daemon-attack-surface) is privileged. A container shares the Linux kernel and cannot guarantee isolation against every vulnerability or resource attack. Use a separate disposable VM for higher-risk material. An external agent with independent host tools must also obey your trust policy.

Run `cargo test --manifest-path core/Cargo.toml --locked --lib sandbox` to exercise trusted protocol fixtures, native guest rendering, resource checks and failure handling without a daemon. For an end-to-end test, set `AIRLATHE_SANDBOX_TEST_IMAGE` to the pinned local image ID and run `python -m unittest tests.test_sandbox -v`. Without this explicit test setting the Python suite skips the two live container checks.
