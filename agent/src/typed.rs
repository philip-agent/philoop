//! Editable Python text is data. Only Philoop’s explicitly authorized
//! compiler understands the source. This module never invokes an interpreter.
use super::*;

pub fn template(kind: &str) -> Result<Value> {
    let (source, controls) = match kind {
        "instrument" => (
            include_str!("../../app/src/templates/flare.py"),
            json!([
                {"name":"freq","min":1,"max":24000,"default":440},
                {"name":"gate","min":0,"max":1,"default":0},
                {"name":"level","min":0,"max":1,"default":0.25},
                {"name":"edge","min":0,"max":1,"default":0.3}
            ]),
        ),
        "effect" => (
            include_str!("../../app/src/templates/veil.py"),
            json!([
                {"name":"drive","min":0,"max":1,"default":0.35}
            ]),
        ),
        _ => bail!("Choose instrument or effect"),
    };
    Ok(
        json!({"abi":1,"language":"python","kind":kind,"latency":0,"source":source,"controls":controls}),
    )
}

pub fn read(path: &Path) -> Result<Value> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("py"))
            && path.is_file(),
        "Choose a .py file"
    );
    let mut bytes = vec![];
    fs::File::open(path)?.take(262145).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 262144,
        "Choose at most 262144 bytes of UTF-8 Python"
    );
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let source = String::from_utf8(bytes).context("Choose UTF-8 source")?;
    Ok(json!({"source":source,"sha256":sha}))
}

// Retain the exact UTF-8 source of each reviewed attempt. These copies are
// never read implicitly. Philoop’s immutable node remains authoritative.
pub(crate) fn retain(draft: &Path, items: &[Value]) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    for (i, item) in items.iter().enumerate() {
        if item["spec"]["language"] == "python" {
            if let Some(text) = item["spec"]["source"].as_str() {
                let p = draft.with_extension(format!("{i}.py"));
                fresh(&p, text.as_bytes())?;
                files.push(p);
            }
        }
    }
    Ok(files)
}

/// Include the actual line beside the compiler's location. Dependencies
/// precede the entry point in sorted order in the approved translation unit.
pub(crate) fn diagnostic(item: &Value, error: anyhow::Error) -> anyhow::Error {
    let message = format!("{error:#}");
    let line = message
        .split_once("processor.py:")
        .and_then(|(_, rest)| rest.split(':').next()?.parse::<usize>().ok());
    if item["spec"]["language"] != "python" || line.is_none() {
        return error;
    }
    let index = line.unwrap();
    let mut n = index;
    let deps = item["dependencies"]
        .as_object()
        .into_iter()
        .flatten()
        .collect::<std::collections::BTreeMap<_, _>>();
    let entry = "processor.py".to_owned();
    for (label, source) in deps
        .into_iter()
        .chain(std::iter::once((&entry, &item["spec"]["source"])))
    {
        let Some(text) = source.as_str() else {
            continue;
        };
        let length = text.split('\n').count();
        if n > 0 && n <= length {
            let excerpt: String = text
                .split('\n')
                .nth(n - 1)
                .unwrap()
                .chars()
                .take(220)
                .collect();
            return error.context(format!("Python (typed) {label} line {n}    {excerpt}"));
        }
        n = n.saturating_sub(length)
    }
    error
}

#[test]
fn source_files_are_exact_and_diagnostics_show_the_reviewed_line() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = "x: float = 0.0\r\nimport os\r\n";
    let item = json!({"spec":{"language":"python","source":source},"dependencies":{"before":"# helper\n"}});
    let draft = dir.path().join("example.draft.json");
    let files = retain(&draft, std::slice::from_ref(&item))?;
    assert_eq!(read(&files[0])?["source"], source);
    assert!(retain(&draft, std::slice::from_ref(&item)).is_err());
    assert_eq!(fs::read(&files[0])?, source.as_bytes());
    let error = diagnostic(
        &item,
        anyhow::anyhow!("processor.py:4:1: imports are unsupported"),
    );
    assert!(error.to_string().contains("line 2    import os"));
    Ok(())
}
