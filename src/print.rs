//! Turn an independently authored batch graph into ordinary editable media.
//! Only a trusted caller supplies the renderer. Nothing in a saved recipe
//! can choose an executable, store or input directory.
use super::*;
use music::playlist::Recipe;
use philoop_engine::batch;

pub(crate) struct Print {
    pub file: PathBuf,
    pub recipe: Recipe,
    _dir: tempfile::TempDir,
}

pub fn digest(project: &Value) -> Result<String> {
    batch::digest(project)
}

pub(crate) fn render(root: &Path, view: &Value, cmd: &Value, desktop: bool) -> Result<Print> {
    let project = &cmd["project"];
    let digest = digest(project)?;
    ensure!(
        cmd["checked"] == digest,
        "Review the graph digest before printing"
    );
    ensure!(
        project["rate"] == view["rate"]
            && project["frames"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= view["frames"].as_u64().unwrap()),
        "Use song rate and a duration within the song"
    );
    let output = field(project, "output")?;
    batch::project::validate(project, &[output.to_owned()])?;
    ensure!(project["nodes"].as_object().unwrap().values().all(|n|!matches!(n["op"].as_str(),Some("plugin"|"kernel"|"native"|"processor"))),"Use approved processor builds or a trusted external render and WAV import for executable nodes");
    let binary = if desktop {
        std::env::current_exe()?
            .with_file_name(format!("philoop-render{}", std::env::consts::EXE_SUFFIX))
    } else {
        let p = PathBuf::from(field(cmd, "engine")?);
        ensure!(p.is_absolute(), "Select a trusted absolute renderer path");
        p
    }
    .canonicalize()?;
    let renderer = hash(&binary)?;
    let dir = tempfile::tempdir()?;
    let stage = dir.path().join("inputs");
    fs::create_dir(&stage)?;
    let mut inputs = std::collections::BTreeMap::new();
    for name in batch::project::files(project) {
        ensure!(
            view["score"]["takes"]
                .as_object()
                .is_some_and(|m| m.values().any(|v| v == name))
                && Path::new(name)
                    .components()
                    .all(|v| matches!(v, std::path::Component::Normal(_)))
                && !name.contains([':', '\\']),
            "Use an imported project input"
        );
        let path = root.join(name).canonicalize()?;
        ensure!(path.starts_with(root), "Input outside project");
        let to = stage.join(name);
        fs::create_dir_all(to.parent().context("Input folder")?)?;
        std::io::copy(&mut fs::File::open(path)?, &mut fs::File::create_new(&to)?)?;
        let pin = hash(&to)?;
        ensure!(view["files"][name] == pin, "Changed graph input");
        inputs.insert(name.to_owned(), pin);
    }
    let job = json!({"action":"host_render","root":stage,"project":project,"store":dir.path().join("store"),
      "fresh":true,"retain":"targets","_host":{"binary":binary,"patch_binary":binary,"timeout":cmd["timeout"]},
      "environment":{"worker_sha256":renderer}});
    let result = batch::jobs::render(&job)?;
    let file = dir.path().join("Print.wav");
    batch::export(
        Path::new(field(&result, "manifest")?),
        &file,
        Some(output),
        false,
        false,
    )?;
    ensure!(hash(&binary)? == renderer, "Renderer changed");
    let output_sha256 = hash(&file)?;
    Ok(Print {
        file,
        recipe: Recipe {
            output_sha256,
            project: project.clone(),
            renderer,
            digest,
            inputs,
        },
        _dir: dir,
    })
}
