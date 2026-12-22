use anyhow::{bail, Result};
use rustc_lexer::{tokenize, FrontmatterAllowed, TokenKind};

fn exception(body: &str) -> bool {
    [
        "SAFETY: ",
        "EXTERNAL: ",
        "SPDX-License-Identifier: ",
        "SPDX-FileCopyrightText: ",
        "Copyright ",
    ]
    .iter()
    .any(|prefix| {
        body.strip_prefix(prefix)
            .is_some_and(|s| !s.trim().is_empty())
    })
}

pub fn check(path: &str, source: &str) -> Result<()> {
    let mut offset = 0;
    let mut line = 1;
    let mut continuation = false;
    for token in tokenize(source, FrontmatterAllowed::No) {
        let end = offset + token.len as usize;
        let text = &source[offset..end];
        let lines = text.matches('\n').count();
        continuation = match token.kind {
            TokenKind::Whitespace => continuation && lines == 1,
            TokenKind::LineComment { doc_style: None } => {
                let follows_reason = continuation && text.starts_with("//   ");
                if !follows_reason && !exception(text[2..].trim_start()) {
                    bail!(
                        "{path}:{line}: remove narration, name the operation or enforce the constraint with a type or test. \
                         Reserve // SAFETY: for safety invariants and // EXTERNAL: for platform or protocol constraints. \
                         Indent continuation lines with three spaces after //."
                    );
                }
                true
            }
            TokenKind::BlockComment {
                doc_style: None, ..
            } => {
                if !text[2..]
                    .strip_suffix("*/")
                    .is_some_and(|s| exception(s.trim_start()))
                {
                    bail!("{path}:{line}: remove the block comment or express its requirement in code or a test");
                }
                false
            }
            _ => false,
        };
        line += lines;
        offset = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_narration_including_trailing_and_nested_comments() {
        for comment in [
            "// do not remove",
            "let a = 1; // workaround",
            "f(/* optional */ true);",
            "/* outer /* nested */ */",
            "/*/",
            "//// banner",
            "/*** banner */",
            "// SAFETY: ",
            "// EXTERNAL:",
            "//   orphaned continuation",
        ] {
            let err = check("a.rs", &format!("let x = \"🎹\";\r\n{comment}")).unwrap_err();
            assert!(err.to_string().starts_with("a.rs:2:"), "{err}");
        }
    }

    #[test]
    fn preserves_rustdoc_and_embedded_data() {
        let code = r###"//! Protocol
/// Public API
/** Contract */
fn url<'a>(s: &'a str) {
    let x = "https://host/*";
    let y = br##"a" // not a comment
        /* data */ "##;
    let z = b'/';
}"###;
        check("a.rs", code).unwrap();
        let err = check("a.rs", &format!("{code}\n// actual comment")).unwrap_err();
        assert!(err.to_string().starts_with("a.rs:10:"));
    }

    #[test]
    fn exceptions_end_at_code_or_a_blank_line() {
        let reason =
            "// SAFETY: The buffer outlives the call.\n//   Its length is checked on entry.";
        check("a.rs", reason).unwrap();
        check("a.rs", "// EXTERNAL: Windows normalizes trailing dots.").unwrap();
        check("a.rs", "/* SPDX-License-Identifier: MIT */").unwrap();
        for extra in ["\n// narration", "\n\n//   gap", "\nf();\n//   unrelated"] {
            assert!(check("a.rs", &format!("{reason}{extra}")).is_err());
        }
    }
}
