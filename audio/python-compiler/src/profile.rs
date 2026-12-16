//! Validate ordinary Python syntax before invoking Waspy. Authoring never
//! evaluates annotations, initializers, decorators, imports or user functions.
use anyhow::{bail, ensure, Context, Result};
use rustpython_parser::{
    ast::{self, CmpOp, Constant, Expr, Operator, Ranged, Stmt, UnaryOp},
    lexer::{self, LexicalErrorType},
    text_size::TextSize,
    Mode, Parse, ParseErrorType, Tok,
};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;

type Names = BTreeSet<String>;

fn location(src: &str, byte: usize) -> String {
    let head = &src[..src.floor_char_boundary(byte.min(src.len()))];
    format!(
        "processor.py:{}:{}",
        1 + head.matches('\n').count(),
        1 + head.rsplit('\n').next().unwrap().chars().count()
    )
}
fn typed(expr: Option<&Expr>) -> bool {
    matches!(expr,Some(Expr::Name(n)) if n.id.as_str()=="float")
}
fn name(expr: &Expr) -> Option<&str> {
    if let Expr::Name(n) = expr {
        Some(n.id.as_str())
    } else {
        None
    }
}
fn literal(expr: &Expr) -> bool {
    match expr {
        Expr::Constant(c) => matches!(c.value,Constant::Float(v) if v.is_finite()),
        Expr::UnaryOp(op) if op.op == UnaryOp::USub => {
            matches!(op.operand.as_ref(),Expr::Constant(c) if matches!(c.value,Constant::Float(v) if v.is_finite()))
        }
        _ => false,
    }
}

struct Scope<'a> {
    source: &'a str,
    globals: &'a Names,
    functions: &'a BTreeMap<String, usize>,
    writable: Names,
}

impl Scope<'_> {
    fn at(&self, node: &impl Ranged) -> String {
        location(self.source, node.start().into())
    }

    fn expr(&self, x: &Expr, defined: &Names) -> Result<()> {
        match x {
            _ if literal(x) => (),
            Expr::Name(n) if defined.contains(n.id.as_str()) || self.globals.contains(n.id.as_str()) => (),
            Expr::BinOp(b) if matches!(b.op, Operator::Add | Operator::Sub | Operator::Mult | Operator::Div) => {
                self.expr(&b.left, defined)?;
                self.expr(&b.right, defined)?;
            }
            Expr::UnaryOp(op) if op.op == UnaryOp::USub => self.expr(&op.operand, defined)?,
            Expr::Call(c) => {
                let callable = name(&c.func).and_then(|n| self.functions.get(n));
                ensure!(
                    callable == Some(&c.args.len()) && c.keywords.is_empty(),
                    "{}: call an earlier typed helper with positional floats. Dynamic calls and NumPy are unsupported",
                    self.at(x)
                );
                for arg in &c.args {
                    self.expr(arg, defined)?;
                }
            }
            _ => bail!(
                "{}: expected a defined float, float literal (such as 1.0), arithmetic or typed helper call",
                self.at(x)
            ),
        }
        Ok(())
    }

    // Keep definite assignments through branches. Reject implicit None.
    fn block(&self, stmts: &[Stmt], defined: &mut Names) -> Result<bool> {
        let mut returns = false;
        for stmt in stmts {
            let loc = self.at(stmt);
            ensure!(!returns, "{loc}: unreachable statement");
            let (target, rhs) = match stmt {
                Stmt::Return(r) => {
                    let Some(val) = &r.value else {
                        bail!("{loc}: expected a float return value")
                    };
                    self.expr(val, defined)?;
                    returns = true;
                    continue;
                }
                Stmt::If(i) => {
                    let Expr::Compare(c) = i.test.as_ref() else {
                        bail!("{loc}: if needs one float comparison")
                    };
                    ensure!(
                        matches!(&c.ops[..], [CmpOp::Gt | CmpOp::Lt | CmpOp::GtE | CmpOp::LtE | CmpOp::Eq | CmpOp::NotEq]),
                        "{loc}: expected a single numeric comparison"
                    );
                    self.expr(&c.left, defined)?;
                    self.expr(&c.comparators[0], defined)?;
                    let (mut yes, mut no) = (defined.clone(), defined.clone());
                    let a = self.block(&i.body, &mut yes)?;
                    let b = self.block(&i.orelse, &mut no)?;
                    returns = a && b;
                    *defined = if a { no } else if b { yes } else {
                        yes.intersection(&no).cloned().collect()
                    };
                    continue;
                }
                Stmt::For(f) => {
                    ensure!(
                        repeat_count(f).is_some(),
                        "{loc}: only for _ in range(N) with literal count 1 through 16 is supported"
                    );
                    ensure!(!self.block(&f.body, &mut defined.clone())?, "{loc}: return outside the loop");
                    continue;
                }
                Stmt::Assign(a) if a.targets.len() == 1 => (&a.targets[0], a.value.as_ref()),
                Stmt::AnnAssign(a) if typed(Some(&a.annotation)) && a.value.is_some() => {
                    (a.target.as_ref(), a.value.as_deref().unwrap())
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => bail!("{loc}: imports are unsupported, including NumPy"),
                _ => bail!("{loc}: unsupported statement, use scalar assignments, if, bounded for or return"),
            };
            let Some(key) = name(target) else {
                bail!("{loc}: assignment requires a scalar name")
            };
            ensure!(
                !self.functions.contains_key(key)
                    && !matches!(key, "range" | "float" | "tick" | "_"),
                "{loc}: reserved name"
            );
            ensure!(
                !self.globals.contains(key)
                    || (self.writable.contains(key) && matches!(stmt, Stmt::Assign(_))),
                "{loc}: declare module state global before assignment"
            );
            self.expr(rhs, defined)?;
            defined.insert(key.to_owned());
        }
        Ok(returns)
    }
}

// Waspy's generic range object uses a heap. Expand only validated,
// index-free literal repetitions, retaining original source locations.
// Bound the expanded tree, including nested loops, before cloning bodies.
fn repeat_count(stmt: &ast::StmtFor) -> Option<usize> {
    let Expr::Call(c) = stmt.iter.as_ref() else {
        return None;
    };
    let [Expr::Constant(k)] = &c.args[..] else {
        return None;
    };
    let Constant::Int(i) = &k.value else {
        return None;
    };
    let n = i.to_string().parse::<usize>().ok()?;
    (name(&c.func) == Some("range")
        && c.keywords.is_empty()
        && stmt.orelse.is_empty()
        && name(&stmt.target) == Some("_")
        && (1..=16).contains(&n))
    .then_some(n)
}

fn expand(source: &str, body: &[Stmt], budget: &mut usize) -> Result<ast::Suite> {
    let mut expanded = Vec::new();
    for stmt in body {
        let cost: usize = stmt.range().len().into();
        *budget = budget.checked_sub(cost + 64).with_context(|| {
            format!(
                "{}: expanded source budget exceeded",
                location(source, stmt.start().into())
            )
        })?;
        if let Stmt::For(f) = stmt {
            for _ in 0..repeat_count(f).context("invalid repetition")? {
                expanded.extend(expand(source, &f.body, budget)?);
            }
        } else {
            let mut item = stmt.clone();
            if let Stmt::If(i) = &mut item {
                i.body = expand(source, &i.body, budget)?;
                i.orelse = expand(source, &i.orelse, budget)?;
            }
            expanded.push(item);
        }
    }
    Ok(expanded)
}

// Give all user bindings a private namespace so Waspy resolves helpers
// such as bool or abs as ordinary functions. This is injective even when
// authors use our prefix themselves. Keep profile syntax and the ABI entry.
fn symbol(name: &str) -> String {
    if matches!(name, "tick" | "float" | "range" | "_") {
        name.to_owned()
    } else {
        format!("py_{name}")
    }
}

// Restore the actual lexeme by source offset on structured parser errors.
// The same binding can have multiple spellings, even within one expression.
fn diagnostic(
    source: &str,
    authored: &BTreeMap<TextSize, String>,
    mut error: rustpython_parser::ParseError,
) -> anyhow::Error {
    match &mut error.error {
        ParseErrorType::Lexical(
            LexicalErrorType::DuplicateArgumentError(name)
            | LexicalErrorType::DuplicateKeywordArgumentError(name),
        )
        | ParseErrorType::UnrecognizedToken(Tok::Name { name }, _)
        | ParseErrorType::ExtraToken(Tok::Name { name }) => {
            if let Some(original) = authored.get(&error.offset) {
                name.clone_from(original);
            }
        }
        _ => {}
    }
    anyhow::anyhow!("{}: {}", location(source, error.offset.into()), error.error)
}

pub fn check(source: &str, expected: &[&str]) -> Result<(String, ast::Suite)> {
    // Python compares names after NFKC normalization. Change only the lexer
    // payload, preserving the reviewed source, comments and original token
    // ranges for errors and the expansion budget. The lexer also accepts
    // some emoji that are not valid Python identifiers.
    let mut authored = BTreeMap::new();
    let mut tokens = Vec::new();
    for token in lexer::lex(source, Mode::Module) {
        let mut token = token;
        if let Ok((Tok::Name { name }, span)) = &mut token {
            let mut chars = name.chars();
            ensure!(
                chars
                    .next()
                    .is_some_and(|ch| ch == '_' || unicode_ident::is_xid_start(ch))
                    && chars.all(unicode_ident::is_xid_continue),
                "{}: invalid Python identifier {name}",
                location(source, span.start().into())
            );
            let canonical: String = name.nfkc().collect();
            ensure!(
                !matches!(canonical.as_str(), "__debug__" | "True" | "False" | "None"),
                "{}: reserved Python name {name}",
                location(source, span.start().into())
            );
            authored.insert(span.start(), std::mem::replace(name, symbol(&canonical)));
        }
        let done = token.is_err();
        tokens.push(token);
        if done {
            break;
        }
    }
    let suite = ast::Suite::parse_tokens(tokens, "processor.py")
        .map_err(|e| diagnostic(source, &authored, e))?;
    let mut globals = Names::new();
    let mut functions = BTreeMap::new();
    let mut tick = None;
    for stmt in &suite {
        let loc = location(source, stmt.start().into());
        match stmt {
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                bail!("{loc}: imports are unsupported, including NumPy")
            }
            Stmt::AnnAssign(a) => {
                let Some(key) = name(&a.target) else {
                    bail!("{loc}: expected a float state name")
                };
                ensure!(
                    globals.len() < 128,
                    "{loc}: state limit is 128 float globals"
                );
                ensure!(
                    typed(Some(&a.annotation))
                        && a.value.as_deref().is_some_and(literal)
                        && functions.is_empty()
                        && !matches!(key, "range" | "float" | "tick" | "_")
                        && globals.insert(key.to_owned()),
                    "{loc}: declare unique float globals initialized to float literals before functions"
                );
            }
            Stmt::FunctionDef(f) => {
                let id = f.name.as_str();
                let args = &f.args;
                ensure!(
                    functions.len() < 32,
                    "{loc}: limit is 32 functions including tick"
                );
                if matches!(id, "range" | "float" | "_") {
                    let (at, original) = authored
                        .range(f.start()..f.end())
                        .next()
                        .with_context(|| format!("{loc}: reserved helper name"))?;
                    bail!(
                        "{}: reserved helper name {original}",
                        location(source, (*at).into())
                    );
                }
                ensure!(
                    f.decorator_list.is_empty()
                        && f.type_params.is_empty()
                        && typed(f.returns.as_deref())
                        && args.posonlyargs.is_empty()
                        && args.kwonlyargs.is_empty()
                        && args.vararg.is_none()
                        && args.kwarg.is_none()
                        && !functions.contains_key(id)
                        && !globals.contains(id),
                    "{loc}: expected a unique float function without decorators, generics or variable arguments"
                );
                let mut defined = Names::new();
                for a in &args.args {
                    let k = a.def.arg.as_str();
                    ensure!(
                        typed(a.def.annotation.as_deref())
                            && a.default.is_none()
                            && !globals.contains(k)
                            && !functions.contains_key(k)
                            && !matches!(k, "float" | "range" | "tick" | "_")
                            && defined.insert(k.to_owned()),
                        "{}: expected unique required parameters annotated float",
                        location(source, a.def.start().into())
                    );
                }
                if id == "tick" {
                    ensure!(
                        args.args
                            .iter()
                            .map(|a| a.def.arg.as_str())
                            .eq(expected.iter().map(|s| symbol(s))),
                        "{loc}: expected tick({}) in declared control order",
                        expected.join(", ")
                    );
                    tick = Some(loc.clone());
                }
                let mut scope = Scope {
                    source,
                    globals: &globals,
                    functions: &functions,
                    writable: Names::new(),
                };
                let mut statements = &f.body[..];
                while let Some((Stmt::Global(g), rest)) = statements.split_first() {
                    let mut originals = authored.range(g.start()..g.end());
                    for n in &g.names {
                        let (at, original) = originals
                            .next()
                            .with_context(|| format!("{}: missing global name", scope.at(g)))?;
                        ensure!(
                            globals.contains(n.as_str()),
                            "{}: undeclared state {original}",
                            location(source, (*at).into())
                        );
                        scope.writable.insert(n.to_string());
                    }
                    statements = rest;
                }
                ensure!(
                    scope.block(statements, &mut defined)?,
                    "{loc}: function must always return a float"
                );
                functions.insert(id.to_owned(), args.args.len());
            }
            _ => bail!(
                "{loc}: only typed functions and literal float state are allowed at module scope"
            ),
        }
    }
    let tick = tick.context("processor.py:1:1: missing typed tick function")?;
    let mut suite = suite;
    let mut budget = 524288;
    for stmt in &mut suite {
        if let Stmt::FunctionDef(f) = stmt {
            f.body = expand(source, &f.body, &mut budget)?;
        }
    }
    Ok((tick, suite))
}

#[test]
fn reject_dynamic_and_unbounded_sources_at_author_locations() {
    for (src, at) in [
        ("from numpy import sin", "1:1: imports"),
        ("@run()\ndef tick(rate: float) -> float:\n    return rate", "2:1: expected"),
        ("def tick(rate) -> float:\n    return rate", "1:10: expected"),
        ("def tick(rate: float) -> float:\n    return __import__('os')", "2:12: call"),
        ("def tick(rate: float) -> float:\n    return tick(rate)", "2:12: call"),
        ("def tick(rate: float) -> float:\n    while True:\n        pass", "2:5: unsupported"),
        ("def tick(rate: float) -> float:\n    if rate > 0.0:\n        return rate", "1:1: function"),
        ("def tick(rate: float) -> float:\n    if rate > 0.0:\n        y = rate\n    return y", "4:12: expected"),
        ("def tick(rate: float) -> float:\n    for _ in range(17):\n        rate = rate + 1.0\n    return rate", "2:5: only"),
        ("def tick(rate: float) -> float:\n    for _ in range(16):\n        for _ in range(16):\n            for _ in range(16):\n                for _ in range(16):\n                    rate = rate + 1.0\n    return rate", "expanded source budget"),
    ] {
        let msg = check(src, &["rate"]).unwrap_err().to_string();
        assert!(msg.starts_with("processor.py:") && msg.contains(at), "{msg}");
    }
}

#[test]
fn normalized_duplicates_and_errors_use_original_token_positions() {
    for (src, loc) in [
        ("def tick(rate: float, x: float, \u{1d465}: float) -> float:\n    return x", "1:33"),
        ("K: float = 0.0\n\u{212a}: float = 1.0", "2:1"),
        ("def K(v: float) -> float:\n    return v\ndef \u{212a}(v: float) -> float:\n    return v", "3:1"),
        ("def tick(rate: float) -> float:\r\n    \u{1d465} = 1.0 + bad\r\n    return x", "2:15"),
        ("def tick(rate: float) -> float:\n    \u{1f600} = 1.0\n    return rate", "2:5"),
    ] {
        let err = check(src, &["rate"]).unwrap_err().to_string();
        assert!(err.starts_with(&format!("processor.py:{loc}:")), "{err}");
    }
}

#[test]
fn reject_reserved_names_and_report_actual_count_limits() {
    for (src, loc) in [
        ("__debug__: float = 0.25", "1:1"),
        ("def __debug__(v: float) -> float:\n    return v", "1:5"),
        (
            "def tick(__debug__: float) -> float:\n    return 0.0",
            "1:10",
        ),
        (
            "def tick(rate: float) -> float:\n    __debug__ = 0.0\n    return rate",
            "2:5",
        ),
        (
            "def tick(rate: float) -> float:\n    global __debug__\n    return rate",
            "2:12",
        ),
    ] {
        let msg = check(src, &["rate"]).unwrap_err().to_string();
        assert!(
            msg.contains(&format!("{loc}: reserved Python name __debug__")),
            "{msg}"
        );
    }
    for name in ["range", "float", "_"] {
        let src = format!("def {name}(a: float) -> float:\n    return a");
        assert!(check(&src, &["rate"])
            .unwrap_err()
            .to_string()
            .contains("reserved helper"));
    }
    let mut helpers = String::new();
    let mut globals = String::new();
    for i in 0..32 {
        helpers.push_str(&format!("def h{i}(a: float) -> float:\n    return a\n"));
    }
    for i in 0..128 {
        globals.push_str(&format!("v{i}: float = 0.0\n"));
    }
    let tick = "def tick(rate: float) -> float:\n    return rate";
    let max = helpers.rfind("def h31").unwrap();
    check(&format!("{globals}{}{tick}", &helpers[..max]), &["rate"]).unwrap();
    let err = check(&format!("{helpers}{tick}"), &["rate"]).unwrap_err();
    assert!(
        err.to_string()
            .contains("65:1: limit is 32 functions including tick"),
        "{err}"
    );
    let err = check(
        &format!("{globals}overflow: float = 0.0\n{tick}"),
        &["rate"],
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("129:1: state limit is 128 float globals"),
        "{err}"
    );
}

#[test]
fn diagnostics_quote_the_exact_authored_identifier_at_the_failing_offset() {
    for (source, expected) in [
        (
            "f(py_x=1.0, py_x=2.0)",
            "1:13: keyword argument repeated: py_x",
        ),
        (
            "def tick(rate: float, x: float, x: float) -> float:\n    return x",
            "1:33: duplicate argument 'x'",
        ),
        (
            "def attack(k: float, k: float) -> float:\n    return k",
            "1:22: duplicate argument 'k'",
        ),
        (
            "def tick(rate: float, py_x: float, py_x: float) -> float:\n    return py_x",
            "1:36: duplicate argument 'py_x'",
        ),
        (
            "def tick(rate: float, x: float) -> float:\n    return x rate",
            "2:14: invalid syntax. Got unexpected token 'rate'",
        ),
        (
            "def tick(rate: float, x: float) -> float:\n    return x py_rate",
            "2:14: invalid syntax. Got unexpected token 'py_rate'",
        ),
        (
            "def tick(rate: float, x: float, \u{1d465}: float) -> float:\n    return x",
            "1:33: duplicate argument '\u{1d465}'",
        ),
        (
            "def tick(rate: float, \u{3bc}: float, \u{b5}: float) -> float:\n    return rate",
            "1:33: duplicate argument '\u{b5}'",
        ),
        (
            "def tick(rate: float, x: float) -> float:\r\n    return x \u{212a}",
            "2:14: invalid syntax. Got unexpected token '\u{212a}'",
        ),
        (
            "def tick(rate: float, x: float) -> float:\n    global py_\u{212a}\n    return rate",
            "2:12: undeclared state py_\u{212a}",
        ),
        (
            "def \u{1d453}loat(x: float) -> float:\n    return x",
            "1:5: reserved helper name \u{1d453}loat",
        ),
        (
            "def tick(rate: float) -> float:\n    __d\u{1d452}bug__ = rate\n    return rate",
            "2:5: reserved Python name __d\u{1d452}bug__",
        ),
    ] {
        let err = check(source, &["rate", "x"]).unwrap_err().to_string();
        assert!(
            err.starts_with(&format!("processor.py:{expected}")),
            "{err}"
        );
    }
}
