//! Session controller. Only the independent audio process touches devices.
//! Nothing here runs on a device thread.
use super::*;
use std::{
    io::{BufRead, BufReader, Seek},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, LazyLock, Mutex,
    },
    thread,
    time::Duration,
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const INTERRUPT_POLL: Duration = Duration::from_millis(100);

fn default(body: &mut Value, key: &str, value: Value) {
    if body[key].is_null() {
        body[key] = value;
    }
}

// Resolve host-only options before sending a strict plan. Never use a path
// from the graph or a monitor node to select the interpreter or worker.
fn prepare(request: &Value) -> Result<Value> {
    let mut body = request.clone();
    let map = body.as_object_mut().context("expected a session request")?;
    for key in [
        "action", "binary", "wait", "token", "env", "python", "script",
    ] {
        map.remove(key);
    }
    if let Some(path) = map.remove("wav") {
        ensure!(!map.contains_key("backing"), "duplicate backing WAV");
        map.insert("backing".into(), path);
    }
    if let Some(gain) = map.remove("gain") {
        ensure!(!map.contains_key("backing_gain"), "duplicate backing gain");
        map.insert("backing_gain".into(), gain);
    }
    let root = map.remove("root").unwrap_or_default();
    for key in ["graph", "taps", "effects"] {
        if map.get(key).is_some_and(Value::is_null) {
            map.remove(key);
        }
    }

    let rehearsal = body["mode"] == "rehearse";
    let graph = !body["graph"].is_null();
    let monitor = !body["monitor_file"].is_null();
    ensure!(
        !rehearsal || !graph || monitor,
        "rehearsing a Live graph requires monitor_file"
    );
    let gain = if rehearsal && monitor && !graph {
        1.
    } else {
        0.
    };
    default(&mut body, "monitor_gain", json!(gain));
    default(&mut body, "backing_gain", json!(1.));
    default(&mut body, "output_channels", json!(2));
    default(&mut body, "slots", json!(128));
    if matches!(text(&body, "mode"), "perform" | "record") {
        default(&mut body, "rate", json!(48000));
    }
    if body["mode"] == "record" {
        default(&mut body, "channels", json!(2));
    }

    if graph || body["mode"] == "perform" {
        ensure!(
            body["graph"].is_object(),
            "graph must be a Live graph object"
        );
        ensure!(
            body["monitor_gain"].as_f64() == Some(0.) && body["backing_gain"].as_f64() == Some(1.),
            "a Live graph replaces monitor and backing gains"
        );
    }
    if !body["taps"].is_null() {
        ensure!(graph, "taps require a Live graph");
        ensure!(
            body["taps"].is_array()
                && list(&body["taps"])
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| !s.is_empty())),
            "taps must be a list of signal names"
        );
    }
    if !body["effects"].is_null() {
        ensure!(
            !rehearsal || monitor,
            "monitor effects require a monitor_file in rehearsal"
        );
        ensure!(
            graph || body["monitor_gain"].as_f64() != Some(0.),
            "monitor effects require a nonzero monitor_gain or graph"
        );
        default(&mut body, "block", json!(512));
        ensure!(body["block"] == 512, "monitor effects require block=512");
        let effects = body["effects"].take();
        let (chain, root) = if effects.is_object() {
            ensure!(root.is_null(), "duplicate monitor root");
            (&effects["chain"], &effects["root"])
        } else {
            (&effects, &root)
        };
        let root = std::path::absolute(root.as_str().unwrap_or("."))?;
        let chain = replay::dispatch(&json!({"action":"pin_effects","chain":chain}))?;
        body["effects"] = json!({"root":root,"chain":chain});
    } else {
        ensure!(root.is_null(), "root requires monitor effects");
        default(&mut body, "block", json!(256));
    }
    Ok(body)
}

fn launch_command(request: &Value, body: &Value) -> Result<Command> {
    let mut cmd = crate::helper(text(request, "binary"));
    cmd.arg("run");
    if let Some(chain) = body["effects"]["chain"].as_array() {
        if chain.iter().all(|n| n["op"] == "plugin") {
            cmd.arg("--clap-monitor");
        } else {
            let python = request["python"]
                .as_str()
                .context("Python monitor requires an interpreter")?;
            let script = request["script"]
                .as_str()
                .context("Python monitor requires a worker")?;
            cmd.args(["--monitor", python, script]);
            for (name, value) in fields(&request["env"]) {
                cmd.env(name, value.as_str().context("invalid monitor environment")?);
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and does not access the heap.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

fn devices(binary: &str) -> Result<Value> {
    let mut output = tempfile::tempfile()?;
    let mut diagnostic = tempfile::tempfile()?;
    let process = crate::helper(binary)
        .arg("devices")
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(diagnostic.try_clone()?)
        .spawn()?;
    let mut child = scopeguard::guard(process, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("{}", error_message(&mut diagnostic, status));
            }
            output.rewind()?;
            return Ok(serde_json::from_reader(output)?);
        }
        ensure!(
            start.elapsed() < COMMAND_TIMEOUT,
            "device discovery timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn error_message(file: &mut fs::File, status: std::process::ExitStatus) -> String {
    let mut bytes = Vec::new();
    if file
        .rewind()
        .and_then(|_| file.read_to_end(&mut bytes))
        .is_ok()
        && !bytes.is_empty()
    {
        return String::from_utf8_lossy(&bytes).trim().to_owned();
    }
    format!("audio process exited with {status}")
}

enum Response {
    Reply(Value),
    Closed,
    Failed(String),
}
type Completion = std::result::Result<Value, String>;

/// The state lock is held only for in-memory handoffs. A blocked graph write
/// or command wait must never prevent a concurrent stop and finalization.
#[derive(Default)]
struct State {
    input: Option<mpsc::Sender<Vec<u8>>>,
    disconnected: bool,
    finished: Option<Completion>,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

struct Session {
    state: Shared,
    // The wire has no sequence numbers. Serialize commands through receipt
    // and permanently close the command path if a reply could arrive late.
    commands: Option<Mutex<mpsc::Receiver<Response>>>,
}

fn read_output(output: impl Read, replies: &mpsc::Sender<Response>) -> Result<Value> {
    let mut report = None;
    let mut reader = BufReader::new(output);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let result = (|| -> Result<()> {
            let msg = decode(&line, true)?;
            let fields = msg.as_object().context("expected an object")?;
            ensure!(report.is_none(), "unexpected message after report");
            if fields.len() == 1 && (msg["reply"].is_object() || msg["error"].is_string()) {
                let _ = replies.send(Response::Reply(msg));
            } else if fields.contains_key("mode")
                && !fields.contains_key("reply")
                && !fields.contains_key("error")
            {
                report = Some(msg);
            } else {
                bail!("expected a reply, command error or final report");
            }
            Ok(())
        })();
        if let Err(e) = result {
            let error = format!("invalid audio process response: {e:#}");
            let _ = replies.send(Response::Failed(error.clone()));
            // Let a process finishing a large report or a take flush stdout.
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
            bail!("{error}");
        }
    }
    report.context("missing final Live report")
}

fn wire(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() <= crate::LINE_LIMIT,
        "message exceeds {} bytes",
        crate::LINE_LIMIT
    );
    Ok(bytes)
}

impl Session {
    fn start(request: &Value) -> Result<Self> {
        let body = prepare(request)?;
        let initial = wire(&body)?;
        let mut diagnostic = tempfile::tempfile()?;
        let process = launch_command(request, &body)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(diagnostic.try_clone()?)
            .spawn()?;
        // If a helper thread cannot be created, reap the waiting process.
        // The initial message is sent only after both threads have started.
        let mut child = scopeguard::guard(process, |mut child| {
            let _ = child.kill();
            let _ = child.wait();
        });
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        Self::connect(
            input,
            output,
            initial,
            !body["graph"].is_null(),
            move || {
                let status = scopeguard::ScopeGuard::into_inner(child).wait()?;
                if !status.success() {
                    bail!("{}", error_message(&mut diagnostic, status));
                }
                Ok(())
            },
        )
    }

    fn connect(
        mut input: impl Write + Send + 'static,
        output: impl Read + Send + 'static,
        initial: Vec<u8>,
        graph: bool,
        finish: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (send, outgoing) = mpsc::channel::<Vec<u8>>();
        let (replies, incoming) = mpsc::channel();
        let state = Shared::default();
        state.0.lock().unwrap().input = Some(send.clone());
        let errors = replies.clone();
        let writer = thread::Builder::new()
            .name("airlathe-live-input".into())
            .spawn(move || {
                for bytes in outgoing {
                    if input.write_all(&bytes).and_then(|_| input.flush()).is_err() {
                        let _ = errors.send(Response::Closed);
                        break;
                    }
                }
            })?;
        let shared = Arc::clone(&state);
        thread::Builder::new()
            .name("airlathe-live-output".into())
            .spawn(move || {
                let report = read_output(output, &replies);
                let _ = replies.send(Response::Closed);
                shared.0.lock().unwrap().input.take();
                let status = finish();
                let written = writer
                    .join()
                    .map_err(|_| anyhow::anyhow!("audio controller writer stopped"));
                let result = status.and(written).and(report);
                shared.0.lock().unwrap().finished = Some(result.map_err(|e| format!("{e:#}")));
                shared.1.notify_all();
            })?;
        let _ = send.send(initial);
        Ok(Self {
            state,
            commands: graph.then(|| Mutex::new(incoming)),
        })
    }

    fn stop(&self) {
        // Closing the input after enqueuing stop preserves ordering, including
        // a replacement larger than pipe capacity, and makes stop idempotent.
        let mut state = self.state.0.lock().unwrap();
        state.disconnected = true;
        if let Some(input) = state.input.take() {
            let _ = input.send(b"stop\n".to_vec());
        }
    }

    fn wait(&self, timeout: Option<Duration>) -> Result<Option<Value>> {
        let (state, ready) = &*self.state;
        let state = state.lock().unwrap();
        let pending = |s: &mut State| s.finished.is_none();
        let state = if let Some(timeout) = timeout {
            ready.wait_timeout_while(state, timeout, pending).unwrap().0
        } else {
            ready.wait_while(state, pending).unwrap()
        };
        match &state.finished {
            Some(Ok(report)) => Ok(Some(report.clone())),
            Some(Err(error)) => bail!("{error}"),
            None => Ok(None),
        }
    }

    fn command(&self, message: &Value, timeout: Duration) -> Result<Option<Value>> {
        let commands = self
            .commands
            .as_ref()
            .context("session has no Live graph")?;
        let bytes = wire(message)?;
        let replies = commands.lock().unwrap();
        let sent = {
            let mut state = self.state.0.lock().unwrap();
            if let Some(Err(error)) = &state.finished {
                bail!("{error}");
            }
            ensure!(state.finished.is_none(), "Live graph has finished");
            ensure!(!state.disconnected, "Live graph controller is closed");
            state.disconnected = true;
            state
                .input
                .as_ref()
                .is_some_and(|tx| tx.send(bytes).is_ok())
        };
        let response = if sent {
            replies.recv_timeout(timeout)
        } else {
            Ok(Response::Closed)
        };
        match response {
            Ok(Response::Reply(mut msg)) => {
                let mut state = self.state.0.lock().unwrap();
                state.disconnected = state.input.is_none();
                if let Some(err) = msg["error"].as_str() {
                    bail!("{err}");
                }
                Ok(Some(msg["reply"].take()))
            }
            Ok(Response::Failed(error)) => bail!("{error}"),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            _ => {
                // A startup failure can close stdin before the reader sees
                // the child's diagnostic. Keep a successfully finalized report.
                self.wait(Some(Duration::from_secs(1)))?;
                bail!("Live graph ended before replying")
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // EOF on its own lets a bounded take finish. The reader continues to
        // drain and reap the child even if the host drops its session object.
        self.state.0.lock().unwrap().input.take();
    }
}

// A token is scoped to this installation and process. No host pointer crosses
// the JSON boundary. In-flight operations keep their own Arc during cleanup.
type Registry = BTreeMap<String, Option<Arc<Session>>>;
static ACTIVE: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);

/// Launch a finite transport or interact with an existing controller. A host
/// supplying wait=false must release the token after its final use.
pub fn run(request: &Value) -> Result<Value> {
    let token = text(request, "token");
    let control = text(request, "control");
    if control.is_empty() {
        if request["mode"] == "devices" {
            return devices(text(request, "binary"));
        }
        if request["wait"] != false {
            return Session::start(request)?
                .wait(None)?
                .context("missing report");
        }
        ensure!(!token.is_empty(), "missing session token");
        // Reserve a token before starting any process. Other sessions must
        // remain controllable while the new one validates monitor binaries.
        {
            let mut active = ACTIVE.lock().unwrap();
            ensure!(!active.contains_key(token), "duplicate session token");
            active.insert(token.to_owned(), None);
        }
        let session = Session::start(request);
        let mut active = ACTIVE.lock().unwrap();
        match session {
            Ok(session) => {
                active.insert(token.to_owned(), Some(Arc::new(session)));
            }
            Err(err) => {
                active.remove(token);
                return Err(err);
            }
        }
        return Ok(json!(true));
    }
    if control == "release" {
        let mut active = ACTIVE.lock().unwrap();
        ensure!(!matches!(active.get(token), Some(None)), "session starting");
        active.remove(token);
        return Ok(json!(true));
    }
    let session = ACTIVE
        .lock()
        .unwrap()
        .get(token)
        .and_then(Option::as_ref)
        .cloned()
        .context("unknown session")?;
    match control {
        "running" => Ok(json!(session.state.0.lock().unwrap().finished.is_none())),
        "command" => Ok(session
            .command(&request["message"], COMMAND_TIMEOUT)?
            .unwrap_or(json!(false))),
        "stop" | "wait" => {
            let timeout = if request["timeout"].is_null() {
                None
            } else {
                let seconds = request["timeout"]
                    .as_f64()
                    .context("invalid wait timeout")?;
                Some(Duration::try_from_secs_f64(seconds.max(0.))?)
            };
            if control == "stop" {
                session.stop();
            }
            Ok(session.wait(timeout)?.unwrap_or(json!(false)))
        }
        _ => bail!("unknown session control"),
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn monitor_interrupts() -> Result<impl Drop> {
    use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_C_EVENT};
    unsafe extern "system" fn handle(event: u32) -> i32 {
        if event != CTRL_C_EVENT {
            return 0;
        }
        INTERRUPTED.store(true, Ordering::Relaxed);
        1
    }
    // SAFETY: the handler uses only a static atomic and lives in the CLI binary.
    if unsafe { SetConsoleCtrlHandler(Some(handle), 1) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(scopeguard::guard((), |_| unsafe {
        SetConsoleCtrlHandler(Some(handle), 0);
    }))
}

#[cfg(unix)]
fn monitor_interrupts() -> Result<impl Drop> {
    extern "C" fn handle(_: libc::c_int) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }
    // SAFETY: the handler uses only a lock-free static atomic. Restore the
    // previous disposition when the CLI is done waiting for the session.
    unsafe {
        let mut previous: libc::sigaction = std::mem::zeroed();
        let mut handler: libc::sigaction = std::mem::zeroed();
        handler.sa_sigaction = handle as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut handler.sa_mask);
        handler.sa_flags = libc::SA_RESTART;
        if libc::sigaction(libc::SIGINT, &handler, &mut previous) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(scopeguard::guard(previous, |previous| {
            libc::sigaction(libc::SIGINT, &previous, std::ptr::null_mut());
        }))
    }
}

/// Wait with a transient Ctrl+C handler in the standalone CLI only. Embedded
/// callers own their application's signal policy and use the token API.
pub fn run_cli(request: &Value) -> Result<Value> {
    if request["mode"] == "devices" {
        return devices(text(request, "binary"));
    }
    INTERRUPTED.store(false, Ordering::Relaxed);
    let _signals = monitor_interrupts()?;
    let session = Session::start(request)?;
    loop {
        if INTERRUPTED.swap(false, Ordering::Relaxed) {
            session.stop();
        }
        if let Some(report) = session.wait(Some(INTERRUPT_POLL))? {
            return Ok(report);
        }
    }
}

#[cfg(test)]
#[path = "tests/session.rs"]
mod tests;
