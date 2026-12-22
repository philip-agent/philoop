use anyhow::{Context, Result};
use proc_macro2::{Span, TokenStream, TokenTree};
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Expr, ExprAssign, ExprField, Lit, LitStr, Member,
};

const TRANSPORT: &str = "app/src/transport.rs";
const MIXER: &str = "app/src/editor/parameter.rs";
const SAVES: &str = "app/src/unsaved.rs";
const EDITS: &str = "app/src/pages.rs";

pub fn check(path: &str, source: &str) -> Result<()> {
    let file = syn::parse_file(source).with_context(|| format!("parse {path}"))?;
    let mut audit = Desktop { path, error: None };
    audit.visit_file(&file);
    audit.error.map_or(Ok(()), Err)
}

struct Desktop<'a> {
    path: &'a str,
    error: Option<anyhow::Error>,
}

impl Desktop<'_> {
    fn require(&mut self, span: Span, owner: &str, feature: &str) {
        if self.path != owner && self.error.is_none() {
            self.error = Some(anyhow::anyhow!(
                "{}:{}: use {feature}. Only {owner} can issue this command or access its state",
                self.path,
                span.start().line,
            ));
        }
    }

    fn commands(&mut self, tokens: TokenStream) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for token in &tokens {
            if let TokenTree::Group(g) = token {
                self.commands(g.stream());
            }
        }
        for fields in tokens.windows(3) {
            let [TokenTree::Literal(key), TokenTree::Punct(colon), value] = fields else {
                continue;
            };
            if colon.as_char() != ':' {
                continue;
            }
            let Ok(key) = syn::parse_str::<LitStr>(&key.to_string()) else {
                continue;
            };
            if key.value() == "direct" {
                self.require(value.span(), EDITS, "Studio::edit");
            }
            if key.value() != "op" {
                continue;
            }
            let Ok(op) = syn::parse_str::<LitStr>(&value.to_string()) else {
                continue;
            };
            match op.value().as_str() {
                "play" | "seek" | "repeat" | "stop" | "play_file" | "play_note" | "pitch" => {
                    self.require(value.span(), TRANSPORT, "the transport API")
                }
                "ride" => self.require(value.span(), MIXER, "a mixer Parameter"),
                "save_song" => {
                    self.require(value.span(), SAVES, "Studio::save_song or save_song_as")
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Desktop<'_> {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if module.ident != "tests" {
            visit::visit_item_mod(self, module);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.commands(mac.tokens.clone());
    }

    fn visit_expr_field(&mut self, field: &'ast ExprField) {
        if matches!(&field.member, Member::Named(name) if name == "transport" || name == "playing" || name == "playing_file")
        {
            self.require(field.span(), TRANSPORT, "the transport API");
        }
        visit::visit_expr_field(self, field);
    }

    fn visit_expr_assign(&mut self, assign: &'ast ExprAssign) {
        if let Expr::Index(index) = &*assign.left {
            if let Expr::Lit(lit) = &*index.index {
                if matches!(&lit.lit, Lit::Str(key) if key.value() == "direct") {
                    self.require(index.span(), EDITS, "Studio::edit");
                }
            }
        }
        visit::visit_expr_assign(self, assign);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_constructs_desktop_commands() {
        for (owner, statement) in [
            (TRANSPORT, r#"self.send(json!({"op":"play_file"}));"#),
            (
                TRANSPORT,
                r#"dispatch!(serde_json::json!({"op": "seek"}));"#,
            ),
            (TRANSPORT, "self.playing_file = true;"),
            (TRANSPORT, "studio.transport = Default::default();"),
            (MIXER, r##"let cmd = json!({"op":r#"ride"#});"##),
            (SAVES, r#"self.dispatch(json!({"op":"save_song"}));"#),
            (EDITS, r#"cmd["direct"] = json!(true);"#),
            (EDITS, r#"self.send(json!({"direct": flag}));"#),
        ] {
            let source = format!("fn bypass() {{\n{statement}\n}}");
            let err = check("app/src/editor.rs", &source).unwrap_err().to_string();
            assert!(err.contains("editor.rs:2:") && err.contains(owner), "{err}");
            check(owner, &source).unwrap();
        }
        check(
            "app/src/editor.rs",
            r#"fn ok() {
            if self.playing() { self.stop(); }
            self.edit(json!({"op":"track","track":"keys","mute":true}));
            label("play_file");
        }"#,
        )
        .unwrap();
    }
}
