use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    visit::{self, Visit},
    Attribute, Block, Expr, ImplItemFn, Item, ItemFn, ItemMod, Macro, Meta, Signature, Stmt,
};

type Facts = BTreeMap<(String, String), usize>;

#[derive(Default)]
struct Evidence {
    checks: Facts,
    exceptions: Facts,
    scope: Vec<String>,
    testing: bool,
    assertions: usize,
}

pub(super) fn review(path: &str, before: &str, after: &str) -> Vec<String> {
    let inspect = |source| {
        let file = syn::parse_file(source).ok()?;
        let mut evidence = Evidence {
            testing: path
                .split('/')
                .any(|p| p == "tests" || p == "tests.rs" || p.ends_with("_tests.rs")),
            ..Evidence::default()
        };
        evidence.visit_file(&file);
        if !evidence.checks.is_empty() {
            evidence.keep("Test file configuration changed", attributes(&file.attrs));
        }
        Some(evidence)
    };
    let (Some(old), Some(new)) = (inspect(before), inspect(after)) else {
        return vec!["Unable to compare Rust tests or lint attributes".into()];
    };
    let mut reasons = BTreeSet::new();
    for (required, actual) in [
        (&old.checks, &new.checks),
        (&new.exceptions, &old.exceptions),
    ] {
        for (key, count) in required {
            if actual.get(key).copied().unwrap_or_default() < *count {
                reasons.insert(key.0.clone());
            }
        }
    }
    reasons.into_iter().collect()
}

fn attributes(attrs: &[Attribute]) -> String {
    let mut tokens = proc_macro2::TokenStream::new();
    for attr in attrs.iter().filter(|a| !a.path().is_ident("doc")) {
        attr.to_tokens(&mut tokens);
    }
    tokens.to_string()
}

fn marked(meta: &Meta, names: &[&str]) -> bool {
    let path = meta.path();
    let conditional = path.is_ident("cfg_attr");
    let cfg = ["cfg", "all", "any"]
        .iter()
        .any(|&name| path.is_ident(name));
    if conditional || cfg && names.contains(&"test") {
        let Meta::List(list) = meta else {
            return true;
        };
        let parse = syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated;
        return list.parse_args_with(parse).map_or(true, |items| {
            items
                .iter()
                .skip(usize::from(conditional))
                .any(|item| marked(item, names))
        });
    }
    path.segments
        .last()
        .is_some_and(|segment| names.iter().any(|&name| segment.ident == name))
}

fn assertion(mac: &Macro) -> bool {
    mac.path.segments.last().is_some_and(|s| {
        let name = s.ident.to_string();
        ["assert", "debug_assert", "prop_assert"]
            .iter()
            .any(|prefix| {
                name.strip_prefix(prefix)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('_'))
            })
    })
}

impl Evidence {
    fn reason(&self, label: &str) -> String {
        format!("{label} {}", self.scope.join("::"))
            .trim_end()
            .to_owned()
    }

    fn keep(&mut self, label: &str, value: String) {
        let key = (self.reason(label), value);
        *self.checks.entry(key).or_default() += 1;
    }

    fn function(&mut self, attrs: &[Attribute], sig: &Signature, block: &Block, prior: usize) {
        let test = attrs.iter().any(|a| marked(&a.meta, &["test"]));
        if !test && !self.testing && prior == self.assertions {
            return;
        }
        let label = if test {
            "Removed or changed test"
        } else {
            "Removed or changed check in"
        };
        let mut body = sig.to_token_stream();
        let mut position = 0;
        for stmt in &block.stmts {
            let direct = match stmt {
                Stmt::Macro(m) if assertion(&m.mac) => Some((&m.attrs, &m.mac)),
                Stmt::Expr(Expr::Macro(m), _) if assertion(&m.mac) => Some((&m.attrs, &m.mac)),
                _ => None,
            };
            if let Some((attrs, mac)) = direct {
                self.keep(
                    label,
                    format!("{position} {} {}", attributes(attrs), mac.to_token_stream()),
                );
            } else {
                stmt.to_tokens(&mut body);
                position += 1;
            }
        }
        self.keep(label, attributes(attrs) + &body.to_string());
    }
}

impl<'ast> Visit<'ast> for Evidence {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if marked(&attr.meta, &["allow", "expect", "ignore"]) {
            let key = (
                self.reason("New lint suppression or ignored test"),
                attr.to_token_stream().to_string(),
            );
            *self.exceptions.entry(key).or_default() += 1;
        }
    }

    fn visit_item_mod(&mut self, module: &'ast ItemMod) {
        self.scope.push(module.ident.to_string());
        let testing = self.testing;
        self.testing |=
            module.ident == "tests" || module.attrs.iter().any(|a| marked(&a.meta, &["test"]));
        let prior = self.checks.len();
        visit::visit_item_mod(self, module);
        if self.testing || prior != self.checks.len() {
            self.keep(
                "Removed or reconfigured test module",
                attributes(&module.attrs),
            );
        }
        self.testing = testing;
        self.scope.pop();
    }

    fn visit_item(&mut self, item: &'ast Item) {
        if self.testing && matches!(item, Item::Const(_) | Item::Static(_) | Item::Macro(_)) {
            self.keep("Changed test fixture", item.to_token_stream().to_string());
        }
        visit::visit_item(self, item);
    }

    fn visit_item_fn(&mut self, f: &'ast ItemFn) {
        self.scope.push(f.sig.ident.to_string());
        let prior = self.assertions;
        visit::visit_item_fn(self, f);
        self.function(&f.attrs, &f.sig, &f.block, prior);
        self.scope.pop();
    }

    fn visit_impl_item_fn(&mut self, f: &'ast ImplItemFn) {
        self.scope.push(f.sig.ident.to_string());
        let prior = self.assertions;
        visit::visit_impl_item_fn(self, f);
        self.function(&f.attrs, &f.sig, &f.block, prior);
        self.scope.pop();
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        self.assertions += usize::from(assertion(mac));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_tests_assertions_and_formatting_preserve_the_old_check() {
        let before = "#[test] fn levels() { assert_eq!(mix(), 42); }";
        let after = "/// More coverage
            #[test] fn levels(){assert!(ready()); assert_eq!(mix(),42);}
            #[test] fn seek() { assert!(playing()); }";
        assert!(review("tests.rs", before, after).is_empty());
        assert!(review("src/lib.rs", "fn mix() { a(); }", "fn mix() { b(); }").is_empty());
    }

    #[test]
    fn preserves_the_test_and_its_conditions() {
        let before = "#[test] fn peak() { let limit = 3; assert!(error() < limit); }";
        for after in [
            String::new(),
            before.replace("#[test]", ""),
            before.replace("#[test]", "#[cfg(any())] #[test]"),
            before.replace("#[test]", "#![cfg(any())] #[test]"),
            before.replace("let", "return; let"),
            before.replace("3", "9"),
            before.replace("error() < limit", "true"),
            before.replace("assert!(error() < limit);", ""),
            before
                .replace("assert!", "if false { assert!")
                .replace("; }", "; } }"),
            "fn broken(".into(),
        ] {
            assert!(!review("src/lib.rs", before, &after).is_empty(), "{after}");
        }
    }

    #[test]
    fn detects_weakened_helpers_fixtures_and_disconnected_test_modules() {
        for (path, before, after) in [
            ("src/lib.rs", "#[cfg(test)] mod unit;", ""),
            ("src/lib.rs", "#[cfg(all(unix, test))] mod unit;", ""),
            ("src/lib.rs", "#[cfg_attr(unix, test)] fn check() {}", ""),
            (
                "tests/levels.rs",
                "const LIMIT: u8 = 1;",
                "const LIMIT: u8 = 8;",
            ),
            (
                "src/lib.rs",
                "fn verify() { assert!(ok()); assert!(ok()); }",
                "fn verify() { assert!(ok()); }",
            ),
            (
                "src/lib.rs",
                "impl T { fn check() { assert!(ready()); } }",
                "impl T { fn check() {} }",
            ),
        ] {
            assert!(!review(path, before, after).is_empty(), "{before}");
        }
    }

    #[test]
    fn new_exceptions_include_nested_conditional_attributes() {
        for attr in [
            "#![allow(warnings)]",
            "#[expect(dead_code)]",
            "#[ignore = \"slow\"]",
            "#[cfg_attr(test, cfg_attr(unix, allow(clippy::all)))]",
        ] {
            let source = format!("{attr} #[test] fn sample() {{}}");
            assert!(!review("new.rs", "", &source).is_empty(), "{attr}");
            assert!(review("new.rs", &source, &source).is_empty());
        }
    }
}
