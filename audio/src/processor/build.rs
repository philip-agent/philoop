use super::*;
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// Discovery only searches operator-selected paths. No probing on project open.
#[derive(Clone, Debug, Serialize)]
pub struct Toolchain {
    pub clang: Option<PathBuf>,
    pub wasm_ld: Option<PathBuf>,
    pub faust: Option<PathBuf>,
    pub rustc: Option<PathBuf>,
    pub cmaj: Option<PathBuf>,
    pub python_compiler: Option<PathBuf>,
}

fn find(key: &str, name: &str) -> Option<PathBuf> {
    if let Some(file) = env::var_os(key) {
        let path = PathBuf::from(file);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
}

fn run(dir: &Path, tool: &Option<PathBuf>, name: &str, args: &[&str]) -> Result<()> {
    let path = tool
        .as_ref()
        .filter(|p| p.is_absolute() && p.is_file())
        .with_context(|| format!("missing trusted {name} executable"))?;
    let mut cmd = crate::helper(path);
    cmd.current_dir(dir)
        .args(args)
        .env("RUSTUP_AUTO_INSTALL", "0");
    let (status, log) =
        crate::batch::worker::supervise(cmd, Duration::from_secs(30), Some(1536 * 1024 * 1024))
            .with_context(|| format!("starting {name}"))?;
    let status = status.with_context(|| format!("{name} timed out"))?;
    ensure!(
        status.success(),
        "{name} failed ({status}): {}",
        String::from_utf8_lossy(&log)
    );
    Ok(())
}
impl Toolchain {
    pub fn discover() -> Self {
        Self {
            clang: find("PHILOOP_CLANG", "clang"),
            wasm_ld: find("PHILOOP_WASM_LD", "wasm-ld"),
            rustc: find("PHILOOP_RUSTC", "rustc"),
            faust: find("PHILOOP_FAUST", "faust"),
            cmaj: find("PHILOOP_CMAJ", "cmaj"),
            python_compiler: find("PHILOOP_PYTHON_COMPILER", "philoop-python"),
        }
    }

    /// Trusted authoring only. Compilers have host file access (includes,
    /// compiler directives, etc). Never pass a digest supplied by a project.
    pub fn compile(&self, spec: &Spec, authorized_digest: &str) -> Result<Program> {
        spec.validate()?;
        ensure!(
            spec.digest() == authorized_digest,
            "processor build not authorized"
        );
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        if spec.language == Language::Python {
            return self.typed_python(spec, dir);
        }
        if spec.language == Language::Rust {
            fs::write(
                dir.join("unit.rs"),
                format!("{}\n{}", include_str!("abi.rs.in"), spec.source),
            )?;
            let mut args = vec![
                "--edition=2021",
                "--target=wasm32-unknown-unknown",
                "--emit=obj",
                "-C",
                "panic=abort",
                "-C",
                "opt-level=3",
                "-C",
                "target-feature=-bulk-memory",
                "unit.rs",
                "-o",
                "unit.o",
            ];
            let sysroot = env::var("PHILOOP_RUST_SYSROOT");
            if let Ok(path) = &sysroot {
                args.extend(["--sysroot", path]);
            }
            run(dir, &self.rustc, "rustc", &args)?;
        } else {
            let source = match spec.language {
                Language::C | Language::Cpp => format!(
                    "{}\nstatic int setup(int rate) {{return 1;}}\n",
                    spec.source
                ),
                Language::Faust => self.faust_source(spec, dir)?,
                Language::Cmajor => self.cmajor_source(spec, dir)?,
                Language::Rust | Language::Python => unreachable!(),
            };
            let cpp = spec.language == Language::Cpp;
            let file = if cpp { "unit.cpp" } else { "unit.c" };
            fs::write(
                dir.join(file),
                format!("{source}\n{}", include_str!("abi.h")),
            )?;
            run(
                dir,
                &self.clang,
                "clang",
                &[
                    "--no-default-config",
                    "--target=wasm32-unknown-unknown",
                    "-O3",
                    "-ffreestanding",
                    "-fno-exceptions",
                    "-fno-rtti",
                    "-fno-builtin",
                    "-I.",
                    "-c",
                    file,
                    "-o",
                    "unit.o",
                ],
            )?;
        }
        let mut link = vec![
            "--no-entry",
            "--export-memory",
            "--export=philoop_tick",
            "--export=philoop_init",
            "--export=__stack_pointer",
            "--initial-memory=131072",
            "--max-memory=131072",
            "--strip-all",
            "unit.o",
            "-o",
            "unit.wasm",
        ];
        if spec.language == Language::Cmajor {
            link.push("cmaj.o");
        }
        run(dir, &self.wasm_ld, "wasm-ld", &link)?;
        let file = dir.join("unit.wasm");
        ensure!(
            fs::metadata(&file)?.len() <= MAX_MODULE as u64,
            "oversized module"
        );
        let mut recipe = Recipe::new();
        recipe.insert(
            "adapter".into(),
            format!(
                "{:x}",
                Sha256::new()
                    .chain_update(include_bytes!("build.rs"))
                    .chain_update(include_bytes!("abi.h"))
                    .chain_update(include_bytes!("abi.rs.in"))
                    .chain_update(include_bytes!("faust.h"))
                    .finalize()
            ),
        );
        for (name, tool) in [
            if spec.language == Language::Rust {
                ("rustc", &self.rustc)
            } else {
                ("clang", &self.clang)
            },
            ("wasm-ld", &self.wasm_ld),
            ("faust", &self.faust),
            ("cmaj", &self.cmaj),
        ] {
            if name == "cmaj" && spec.language != Language::Cmajor {
                continue;
            }
            if name == "faust" && spec.language != Language::Faust {
                continue;
            }
            let mut digest = Sha256::new();
            std::io::copy(
                &mut fs::File::open(tool.as_ref().context("missing compiler")?)?,
                &mut digest,
            )?;
            recipe.insert(name.into(), format!("{:x}", digest.finalize()));
        }
        Program::load(spec, fs::read(file)?, recipe)
    }

    fn typed_python(&self, spec: &Spec, dir: &Path) -> Result<Program> {
        // Keep the reviewed Python bytes intact. Only this named authoring
        // compiler sees them. Neither a Python interpreter nor Cargo is run.
        fs::write(dir.join("processor.py"), &spec.source)?;
        let mut args = vec![
            "--philoop-compile-v1",
            if spec.kind == Kind::Effect {
                "effect"
            } else {
                "instrument"
            },
        ];
        args.extend(spec.controls.iter().map(|c| c.name.as_str()));
        run(
            dir,
            &self.python_compiler,
            "philoop-python (PHILOOP_PYTHON_COMPILER)",
            &args,
        )?;
        let path = dir.join("unit.wasm");
        ensure!(
            fs::metadata(&path)?.len() <= MAX_MODULE as u64,
            "oversized module"
        );
        let recipe = Recipe::from([
            (
                "waspy-1.0.0".into(),
                crate::batch::sha(
                    self.python_compiler
                        .as_deref()
                        .context("missing Python compiler")?,
                )?,
            ),
            (
                "compiler_lock".into(),
                crate::batch::sha(&dir.join("compiler.lock"))?,
            ),
            (
                "intermediate".into(),
                crate::batch::sha(&dir.join("waspy.wasm"))?,
            ),
        ]);
        Program::load(spec, fs::read(path)?, recipe)
    }

    // cmaj's one-frame LLVM exporter produces wasm32 assembly. Its JS
    // exporter describes the same state layout and endpoints. Read metadata
    // as data only. Fail closed if the expected exporter format changes.
    fn cmajor_source(&self, spec: &Spec, dir: &Path) -> Result<String> {
        fs::write(dir.join("unit.cmajor"), &spec.source)?;
        fs::write(
            dir.join("unit.cmajorpatch"),
            r#"{"CmajorVersion":1,"ID":"dev.philoop.dsp","version":"1.0","name":"Unit","source":"unit.cmajor"}"#,
        )?;
        for (target, file) in [("llvm-wasm32", "unit.s"), ("javascript", "unit.js")] {
            run(
                dir,
                &self.cmaj,
                "cmaj",
                &[
                    "generate",
                    &format!("--target={target}"),
                    "--maxFramesPerBlock=1",
                    &format!("--output={file}"),
                    "unit.cmajorpatch",
                ],
            )?;
            ensure!(
                fs::metadata(dir.join(file))?.len() <= 4_194_304,
                "oversized Cmajor output"
            );
        }
        run(
            dir,
            &self.clang,
            "clang",
            &[
                "--no-default-config",
                "--target=wasm32-unknown-unknown",
                "-c",
                "unit.s",
                "-o",
                "cmaj.o",
            ],
        )?;
        let js = fs::read_to_string(dir.join("unit.js"))?;
        let endpoints = |name: &str| -> Result<Vec<Value>> {
            let s = js
                .split_once(name)
                .and_then(|(_, s)| s.split_once("return "))
                .context("unknown Cmajor endpoints")?
                .1;
            Ok(serde_json::Deserializer::from_str(s)
                .into_iter::<Vec<Value>>()
                .next()
                .context("missing endpoints")??)
        };
        let ins = endpoints("getInputEndpoints()")?;
        let outs = endpoints("getOutputEndpoints()")?;
        let stereo = |v: &Value| {
            v["endpointType"] == "stream"
                && v["dataType"] == json!({"type":"vector","element":{"type":"float32"},"size":2})
        };
        let n = usize::from(spec.kind == Kind::Effect);
        ensure!(
            outs.len() == 1
                && stereo(&outs[0])
                && ins.len() == n + spec.controls.len()
                && (n == 0 || stereo(&ins[0])),
            "expected Cmajor stereo streams then controls"
        );
        let mut decl = String::new();
        let mut calls = String::new();
        for (i, (c, v)) in spec.controls.iter().zip(&ins[n..]).enumerate() {
            ensure!(
                v["endpointType"] == "value"
                    && v["dataType"]["type"] == "float32"
                    && v["endpointID"] == c.name,
                "expected float value {}",
                c.name
            );
            decl.push_str(&format!(
                "extern void _setValue_{}(void*,const float*,int);\n",
                c.name
            ));
            calls.push_str(&format!("_setValue_{}(state,knobs+{i},1);\n", c.name));
        }
        let frame = js
            .rsplit_once("exports.advanceOneFrame (")
            .and_then(|(_, s)| s.split_once(')'))
            .and_then(|(s, _)| s.split_once(", "))
            .context("unsupported Cmajor state layout")?;
        let state = frame.0.parse::<u32>()?;
        let io = frame.1.parse::<u32>()?;
        ensure!(
            (state..=state.saturating_add(32768)).contains(&io),
            "Cmajor state budget exceeded"
        );
        // The one-frame IO struct follows declaration order, even though
        // the endpoint manifest groups streams by direction. Read the actual
        // offsets from the same non-SIMD layout as advanceOneFrame.
        let offset = |prefix: &str, marker: &str| -> Result<u32> {
            let body = js
                .rsplit_once(prefix)
                .context("missing Cmajor stream layout")?
                .1;
            let text = body
                .split_once(marker)
                .context("unknown Cmajor stream layout")?
                .1;
            let address = text
                .split([' ', ';'])
                .next()
                .unwrap()
                .parse::<u32>()
                .context("invalid Cmajor stream address")?;
            let bytes = address
                .checked_sub(io)
                .context("stream precedes Cmajor IO")?;
            ensure!(
                bytes == 0 || (n == 1 && bytes == 8),
                "expected adjacent Cmajor stereo streams"
            );
            Ok(bytes / 4)
        };
        let output = offset(
            &format!(
                "this._getOutputFrameInternal_{} =",
                outs[0]["endpointID"]
                    .as_str()
                    .context("missing output ID")?
            ),
            "this._unpack_V2_f32 (",
        )?;
        let input = if n == 1 {
            let pos = offset(
                &format!(
                    "this._setInputFramesInternal_{} =",
                    ins[0]["endpointID"].as_str().context("missing input ID")?
                ),
                "let dest = ",
            )?;
            ensure!(pos != output, "Cmajor stereo streams overlap");
            pos
        } else {
            2
        };
        Ok(format!(
            r#"
        {decl}
        extern void initialise(void*,void*,int,double);
        extern void advanceOneFrame(void*,float*);
        static _Alignas(16) unsigned char state[32768],scratch[4096];
        static int setup(int rate) {{ initialise(state,scratch,1,rate); return 1; }}
        static void tick(float rate,const float *knobs,float *l,float *r) {{
            {calls}
            float io[4]={{0}};
            io[{input}]=*l; io[{input}+1]=*r;
            advanceOneFrame(state,io);
            *l=io[{output}]; *r=io[{output}+1];
        }}"#
        ))
    }
    fn faust_source(&self, spec: &Spec, dir: &Path) -> Result<String> {
        fs::write(dir.join("unit.dsp"), &spec.source)?;
        run(
            dir,
            &self.faust,
            "faust",
            &["-lang", "c", "-single", "-o", "dsp.h", "unit.dsp"],
        )?;
        ensure!(
            fs::metadata(dir.join("dsp.h"))?.len() <= 4_194_304,
            "oversized Faust output"
        );
        fs::write(dir.join("math.h"),"#define fabsf __builtin_fabsf\n#define sqrtf __builtin_sqrtf\n#define floorf __builtin_floorf\n")?;
        fs::write(
            dir.join("stdlib.h"),
            "void* calloc(unsigned long,unsigned long); void free(void*);",
        )?;
        let names = spec
            .controls
            .iter()
            .map(|c| format!("\"{}\"", c.name))
            .collect::<Vec<_>>()
            .join(",");
        let inputs = if spec.kind == Kind::Instrument { 0 } else { 2 };
        Ok(format!("#define INPUTS {inputs}\n#define COUNT {}\nstatic const char *names[32]={{{names}}};\n{}",spec.controls.len(),include_str!("faust.h")))
    }
}
