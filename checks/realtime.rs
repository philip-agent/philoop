use anyhow::{ensure, Context, Result};
use proc_macro2::Span;
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Expr, ExprCall, ExprMethodCall, Macro,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_can_process_preallocated_samples() {
        check(
            "ring.rs",
            r#"
            fn consume(out: &mut [f32]) {
                out.fill(0.0);
                for frame in out.chunks_exact_mut(2) { frame[0] = frame[1].abs(); }
                let _ = "file.read(), vec![], thread::spawn";
            }
        "#,
        )
        .unwrap();
    }

    #[test]
    fn reject_unreviewed_calls_and_macros_even_inside_closures() {
        for code in [
            "let _ = Vec::with_capacity(128);",
            "samples.push(1.0);",
            "let _ = samples.to_vec();",
            "use std::fs as io; io::read(path);",
            "use std::fs::read as fill; fill(path);",
            "let fill = std::fs::read::<&str>; let _ = fill(path);",
            "let _ = path.map_or(default, std::fs::read);",
            "let receive = Vec::with_capacity; let _ = receive(size);",
            "use crate::plugin::Plugin;",
            "file.write_all(bytes);",
            "use std::sync::Mutex;",
            "shared.lock().unwrap();",
            "let _ = || std::thread::spawn(work);",
            "plugin.process_block(in_out);",
            "plugin.process(in_out);",
            "let _ = format!(\"{}\", n);",
            "debug_assert_eq!(samples.to_vec(), other);",
            "let _ = (task.run)();",
            "include!(\"worker.rs\");",
        ] {
            let source = format!("fn callback() {{\n{code}\n}}");
            let err = check("callback.rs", &source).unwrap_err();
            assert!(err.to_string().contains("callback.rs:2:"), "{code}: {err}");
        }
    }
}

const METHODS: &[&str] = &[
    "abs",
    "as_chunks_mut",
    "as_nanos",
    "as_ref",
    "as_mut",
    "chunks",
    "chunks_exact",
    "chunks_exact_mut",
    "chunks_mut",
    "clamp",
    "compare_exchange",
    "copied",
    "copy_from_slice",
    "elapsed",
    "enumerate",
    "exp_m1",
    "expect",
    "fetch_add",
    "fetch_max",
    "fill",
    "filter",
    "get",
    "get_mut",
    "get_or_insert",
    "is_empty",
    "is_finite",
    "is_none",
    "is_some",
    "is_some_and",
    "iter",
    "iter_mut",
    "last",
    "len",
    "load",
    "map_or",
    "max",
    "min",
    "ok",
    "partition_point",
    "pop",
    "position",
    "powf",
    "rem_euclid",
    "saturating_add",
    "saturating_mul",
    "saturating_sub",
    "sin",
    "sin_cos",
    "slots",
    "sqrt",
    "store",
    "take",
    "tanh",
    "to_bits",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "zip",
    "add",
    "backing_frame",
    "before",
    "data",
    "finished",
    "frame",
    "kind",
    "measure",
    "missing",
    "publish",
    "replace",
    "seek",
    "set",
    "tick",
    "update",
    "value",
];

#[derive(Default)]
struct Calls {
    violations: Vec<(usize, String)>,
}

impl Calls {
    fn reject(&mut self, span: Span, call: &str) {
        self.violations.push((span.start().line, call.to_owned()));
    }

    fn check_segment(&mut self, ident: &syn::Ident, qualifier: bool) {
        let name = ident.to_string();
        let name = name.trim_start_matches("r#");
        if matches!(
            name,
            "alloc"
                | "fs"
                | "io"
                | "thread"
                | "Mutex"
                | "RwLock"
                | "plugin"
                | "pact"
                | "pact_host"
                | "libloading"
        ) || (qualifier && matches!(name, "process" | "Vec" | "Box" | "String"))
        {
            self.reject(ident.span(), name);
        }
    }
}

impl<'ast> Visit<'ast> for Calls {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        for (i, segment) in path.segments.iter().enumerate() {
            self.check_segment(&segment.ident, i + 1 < path.segments.len());
        }
        visit::visit_path(self, path);
    }

    fn visit_use_tree(&mut self, tree: &'ast syn::UseTree) {
        use syn::UseTree;
        let name = match tree {
            UseTree::Path(p) => Some(&p.ident),
            UseTree::Name(n) => Some(&n.ident),
            UseTree::Glob(_) | UseTree::Rename(_) => {
                self.reject(tree.span(), "wildcard or aliased import");
                return;
            }
            UseTree::Group(_) => None,
        };
        if let Some(ident) = name {
            self.check_segment(ident, true);
        }
        visit::visit_use_tree(self, tree);
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        let name = match &*call.func {
            Expr::Path(p) if p.qself.is_none() => p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::"),
            _ => "indirect call".into(),
        };
        if !matches!(
            name.as_str(),
            "Some"
                | "f64::from"
                | "u64::from"
                | "f32::from_sample"
                | "T::from_sample"
                | "std::mem::replace"
                | "std::time::Instant::now"
                | "bytemuck::cast"
                | "rtrb::Producer::push"
                | "crate::record::Capture::push"
                | "biquad_coeff"
                | "Input::process"
                | "Output::process"
                | "Receiver::consume"
                | "receive"
                | "fill"
        ) {
            self.reject(call.func.span(), &name);
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let name = call.method.to_string();
        if !METHODS.contains(&name.as_str()) {
            self.reject(call.method.span(), &name);
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        if mac.path.is_ident("debug_assert_eq") {
            if let Ok(args) = mac.parse_body_with(
                syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated,
            ) {
                for arg in &args {
                    self.visit_expr(arg);
                }
                return;
            }
        }
        self.reject(mac.span(), "macro");
    }
}

pub fn check(path: &str, source: &str) -> Result<()> {
    let file = syn::parse_file(source).with_context(|| format!("parse {path}"))?;
    let mut calls = Calls::default();
    calls.visit_file(&file);
    ensure!(
        calls.violations.is_empty(),
        "{}\nKeep allocation, I/O, locks, thread creation and plugins off the device callback. \
         Prepare resources in setup and use preallocated buffers here.",
        calls
            .violations
            .iter()
            .map(|(line, name)| format!("{path}:{line}: unreviewed real-time call: {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    Ok(())
}
