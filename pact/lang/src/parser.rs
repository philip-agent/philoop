//! Recursive-descent + precedence-climbing parser for PACT DSP source.
use crate::{
    ast::*,
    diag::{Diagnostic, SourceMap, Span},
    lexer::{Token, TokenKind},
};
use pact_spec::{ParamCurve, ParamKind, PluginCategory, TelemetryKind};

pub fn parse(tokens: &[Token], map: &SourceMap<'_>) -> Result<Program, Vec<Diagnostic>> {
    let mut p = Parser {
        tokens,
        pos: 0,
        map,
        errors: Vec::new(),
    };
    let prog = p.parse_program();
    if !p.errors.is_empty() {
        return Err(p.errors);
    }
    prog.ok_or_else(|| {
        vec![map.diag(
            Span::new(0, 1),
            "missing `plugin \"Name\" { ... }` header",
            Some("every OpenPlug file must begin with a `plugin \"Name\" { id: \"...\", kind: effect }` block".into()),
        )]
    })
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    map: &'a SourceMap<'a>,
    errors: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn at_eof(&self) -> bool {
        matches!(self.cur().kind, TokenKind::Eof)
    }

    fn advance(&mut self) -> &Token {
        let idx = self.pos.min(self.tokens.len().saturating_sub(1));
        if self.pos < self.tokens.len().saturating_sub(1) {
            self.pos += 1;
        }
        &self.tokens[idx]
    }

    fn check(&self, kind: &TokenKind) -> bool {
        &self.cur().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn error(&mut self, span: Span, msg: impl Into<String>, suggestion: Option<String>) {
        self.errors.push(self.map.diag(span, msg, suggestion));
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> Result<Span, ()> {
        if self.check(kind) {
            Ok(self.advance().span)
        } else {
            let tok = self.cur().clone();
            self.error(
                tok.span,
                format!("expected {what}, found `{}`", describe_token(&tok.kind)),
                None,
            );
            Err(())
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), ()> {
        let tok = self.cur().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.advance();
            Ok((name, tok.span))
        } else {
            self.error(
                tok.span,
                format!("expected {what}, found `{}`", describe_token(&tok.kind)),
                None,
            );
            Err(())
        }
    }

    fn expect_str(&mut self, what: &str) -> Result<(String, Span), ()> {
        let tok = self.cur().clone();
        if let TokenKind::Str(s) = tok.kind {
            self.advance();
            Ok((s, tok.span))
        } else {
            self.error(
                tok.span,
                format!(
                    "expected string literal for {what}, found `{}`",
                    describe_token(&tok.kind)
                ),
                None,
            );
            Err(())
        }
    }

    fn parse_signed_number(&mut self) -> Result<(f64, bool, Span), ()> {
        let start = self.cur().span;
        let neg = self.eat(&TokenKind::Minus);
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Float(v) => {
                self.advance();
                Ok((if neg { -v } else { v }, true, start.merge(tok.span)))
            }
            TokenKind::Int(v) => {
                self.advance();
                Ok((
                    if neg { -(v as f64) } else { v as f64 },
                    false,
                    start.merge(tok.span),
                ))
            }
            _ => {
                self.error(
                    tok.span,
                    format!("expected number, found `{}`", describe_token(&tok.kind)),
                    None,
                );
                Err(())
            }
        }
    }

    fn expect_u32(&mut self, what: &str) -> Result<(u32, Span), ()> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Int(v) if v >= 0 && v <= u32::MAX as i64 => {
                self.advance();
                Ok((v as u32, tok.span))
            }
            _ => {
                self.error(
                    tok.span,
                    format!(
                        "expected non-negative integer for {what}, found `{}`",
                        describe_token(&tok.kind)
                    ),
                    None,
                );
                Err(())
            }
        }
    }

    fn sync_top_level(&mut self) {
        while !self.at_eof() {
            if matches!(
                self.cur().kind,
                TokenKind::Plugin
                    | TokenKind::Param
                    | TokenKind::Telemetry
                    | TokenKind::State
                    | TokenKind::Voice
                    | TokenKind::Fn
                    | TokenKind::Tool
                    | TokenKind::View
            ) {
                break;
            }
            self.advance();
        }
    }

    fn parse_program(&mut self) -> Option<Program> {
        let mut plugin: Option<PluginHeader> = None;
        let mut params = Vec::new();
        let mut telemetry = Vec::new();
        let mut state = Vec::new();
        let mut voice: Option<VoiceBlock> = None;
        let mut functions = Vec::new();
        let mut tools = Vec::new();
        let mut views = Vec::new();

        while !self.at_eof() {
            match self.cur().kind {
                TokenKind::Plugin => match self.parse_plugin_header() {
                    Ok(h) => {
                        if plugin.is_some() {
                            self.error(
                                h.span,
                                "duplicate `plugin` declaration",
                                Some("keep only one `plugin` block per file".into()),
                            );
                        } else {
                            plugin = Some(h);
                        }
                    }
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::Param => match self.parse_param() {
                    Ok(p) => params.push(p),
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::Telemetry => match self.parse_telemetry() {
                    Ok(t) => telemetry.push(t),
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::State => match self.parse_state_block() {
                    Ok(mut fields) => state.append(&mut fields),
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::Voice => match self.parse_voice_block() {
                    Ok(v) => {
                        if voice.is_some() {
                            self.error(
                                v.span,
                                "duplicate `voice` block",
                                Some("combine per-voice state and `render` into one `voice { ... }` block".into()),
                            );
                        } else {
                            voice = Some(v);
                        }
                    }
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::Fn => match self.parse_fn() {
                    Ok(f) => functions.push(f),
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::Tool => match self.parse_tool() {
                    Ok(t) => tools.push(t),
                    Err(()) => self.sync_top_level(),
                },
                TokenKind::View => match self.parse_view() {
                    Ok(v) => views.push(v),
                    Err(()) => self.sync_top_level(),
                },
                _ => {
                    let tok = self.cur().clone();
                    self.error(
                        tok.span,
                        format!(
                            "unexpected token `{}` at top level",
                            describe_token(&tok.kind)
                        ),
                        Some("expected `plugin`, `param`, `telemetry`, `state`, `voice`, `fn`, `tool`, or `view`".into()),
                    );
                    self.advance();
                    self.sync_top_level();
                }
            }
        }

        plugin.map(|plugin| Program {
            plugin,
            params,
            telemetry,
            state,
            voice,
            functions,
            tools,
            views,
        })
    }

    fn parse_plugin_header(&mut self) -> Result<PluginHeader, ()> {
        let start = self.expect(&TokenKind::Plugin, "`plugin`")?;
        let (name, _) = self.expect_str("plugin name")?;
        self.expect(&TokenKind::LBrace, "`{`")?;

        let mut id = None;
        let mut vendor = "PACT".to_string();
        let mut version = "0.1.0".to_string();
        let mut description = String::new();
        let mut category = None;
        let mut voices = None;
        let mut inputs = None;
        let mut outputs = None;
        let mut latency = 0u32;
        let mut tail = 0u32;

        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            let (key, key_span) = self.expect_ident("plugin header property")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            match key.as_str() {
                "id" => id = Some(self.expect_str("plugin id")?.0),
                "vendor" => vendor = self.expect_str("vendor")?.0,
                "version" => version = self.expect_str("version")?.0,
                "description" => description = self.expect_str("description")?.0,
                "kind" => {
                    let (k, kspan) = self.expect_ident("plugin kind (`instrument` or `effect`)")?;
                    category = match k.as_str() {
                        "instrument" => Some(PluginCategory::Instrument),
                        "effect" => Some(PluginCategory::Effect),
                        "utility" => Some(PluginCategory::Utility),
                        _ => {
                            self.error(
                                kspan,
                                format!("unknown plugin kind `{k}`"),
                                Some("use `instrument`, `effect`, or `utility`".into()),
                            );
                            None
                        }
                    };
                }
                "voices" => voices = Some(self.expect_u32("voices")?.0),
                "inputs" => inputs = Some(self.expect_u32("inputs")?.0),
                "outputs" => outputs = Some(self.expect_u32("outputs")?.0),
                "latency" => latency = self.expect_u32("latency")?.0,
                "tail" => tail = self.expect_u32("tail")?.0,
                _ => {
                    self.error(
                        key_span,
                        format!("unknown `plugin` property `{key}`"),
                        Some("valid properties: id, vendor, version, description, kind, voices, inputs, outputs, latency, tail".into()),
                    );
                    return Err(());
                }
            }
            let _ = self.eat(&TokenKind::Comma);
            let _ = self.eat(&TokenKind::Semi);
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?;
        let span = start.merge(end);

        let id = match id {
            Some(v) => v,
            None => slug_id(&name),
        };
        let category = match category {
            Some(c) => c,
            None => {
                self.error(
                    span,
                    "missing `kind` in `plugin` header",
                    Some("add `kind: instrument` or `kind: effect`".into()),
                );
                PluginCategory::Effect
            }
        };

        Ok(PluginHeader {
            name,
            id,
            vendor,
            version,
            description,
            category,
            voices,
            inputs,
            outputs,
            latency,
            tail,
            span,
        })
    }

    fn parse_param(&mut self) -> Result<ParamDecl, ()> {
        let start = self.expect(&TokenKind::Param, "`param`")?;
        let (name, _) = self.expect_ident("parameter name")?;
        self.expect(&TokenKind::Colon, "`:`")?;

        let (kind, mut unit) = self.parse_param_type()?;
        self.expect(&TokenKind::Eq, "`=`")?;

        let default = match self.cur().kind {
            TokenKind::True => {
                self.advance();
                1.0
            }
            TokenKind::False => {
                self.advance();
                0.0
            }
            _ => self.parse_signed_number()?.0,
        };

        let mut min = 0.0;
        let mut max = 1.0;
        let mut has_range = kind == ParamKind::Bool;
        let mut curve = ParamCurve::Linear;
        let mut group = String::new();
        let mut display_name = humanize_ident(&name);
        let mut labels = Vec::new();
        let mut end = self.cur().span;

        if self.eat(&TokenKind::LParen) {
            while !self.check(&TokenKind::RParen) && !self.at_eof() {
                // Check for range `min..max`
                if matches!(
                    self.cur().kind,
                    TokenKind::Minus | TokenKind::Int(_) | TokenKind::Float(_)
                ) {
                    let (lo, _, _) = self.parse_signed_number()?;
                    self.expect(&TokenKind::DotDot, "`..`")?;
                    let (hi, _, _) = self.parse_signed_number()?;
                    min = lo;
                    max = hi;
                    has_range = true;
                } else {
                    let (opt, opt_span) = self.expect_ident("parameter option")?;
                    match opt.as_str() {
                        "linear" => curve = ParamCurve::Linear,
                        "log" => curve = ParamCurve::Log,
                        "exp" => curve = ParamCurve::Exp,
                        "group" => {
                            self.expect(&TokenKind::Colon, "`:`")?;
                            group = self.expect_str("parameter group")?.0;
                        }
                        "name" => {
                            self.expect(&TokenKind::Colon, "`:`")?;
                            display_name = self.expect_str("parameter display name")?.0;
                        }
                        "unit" => {
                            self.expect(&TokenKind::Colon, "`:`")?;
                            unit = self.expect_str("unit")?.0;
                        }
                        "labels" => {
                            self.expect(&TokenKind::Colon, "`:`")?;
                            self.expect(&TokenKind::LBracket, "`[`")?;
                            while !self.check(&TokenKind::RBracket) && !self.at_eof() {
                                labels.push(self.expect_str("label")?.0);
                                if !self.eat(&TokenKind::Comma) {
                                    break;
                                }
                            }
                            self.expect(&TokenKind::RBracket, "`]`")?;
                        }
                        _ => {
                            self.error(
                                opt_span,
                                format!("unknown parameter option `{opt}`"),
                                Some("valid options: min..max, linear, log, exp, group: \"...\", name: \"...\", labels: [...]".into()),
                            );
                            return Err(());
                        }
                    }
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            end = self.expect(&TokenKind::RParen, "`)`")?;
        }
        let _ = self.eat(&TokenKind::Semi);

        let span = start.merge(end);
        let final_kind = if !labels.is_empty() && kind == ParamKind::Int {
            ParamKind::Enum
        } else {
            kind
        };
        if !has_range {
            self.error(
                span,
                format!("parameter `{name}` is missing a `(min..max)` range"),
                Some(format!(
                    "example: `param {name}: f32 = {default} (0.0..1.0)`"
                )),
            );
        }

        Ok(ParamDecl {
            name,
            display_name,
            group,
            unit,
            kind: final_kind,
            min,
            max,
            default,
            curve,
            labels,
            span,
        })
    }

    fn parse_param_type(&mut self) -> Result<(ParamKind, String), ()> {
        if let TokenKind::Str(u) = self.cur().kind.clone() {
            self.advance();
            return Ok((ParamKind::Float, u));
        }
        let (ty, span) = self.expect_ident("parameter type or unit")?;
        let pair = match ty.as_str() {
            "f32" | "float" | "num" => (ParamKind::Float, String::new()),
            "hz" | "Hz" => (ParamKind::Float, "Hz".into()),
            "khz" | "kHz" => (ParamKind::Float, "kHz".into()),
            "ms" => (ParamKind::Float, "ms".into()),
            "s" | "sec" => (ParamKind::Float, "s".into()),
            "db" | "dB" => (ParamKind::Float, "dB".into()),
            "pct" => (ParamKind::Float, "%".into()),
            "st" | "semi" => (ParamKind::Float, "st".into()),
            "x" => (ParamKind::Float, "x".into()),
            "int" | "i32" => (ParamKind::Int, String::new()),
            "bool" => (ParamKind::Bool, String::new()),
            _ => {
                self.error(
                    span,
                    format!("unknown parameter type/unit `{ty}`"),
                    Some("use `f32`, `hz`, `ms`, `s`, `db`, `pct`, `st`, `x`, `int`, `bool`, or a quoted unit string".into()),
                );
                (ParamKind::Float, String::new())
            }
        };
        Ok(pair)
    }

    fn parse_telemetry(&mut self) -> Result<TelemetryDecl, ()> {
        let start = self.expect(&TokenKind::Telemetry, "`telemetry`")?;
        let (name, _) = self.expect_ident("telemetry name")?;
        self.expect(&TokenKind::Colon, "`:`")?;
        let (kind_name, kspan) = self.expect_ident("telemetry kind")?;
        let kind = match kind_name.as_str() {
            "meter" => TelemetryKind::Meter,
            "scope" => TelemetryKind::Scope,
            "spectrum" => TelemetryKind::Spectrum,
            "curve" => TelemetryKind::Curve,
            "voices" => TelemetryKind::Voices,
            "value" | "scalar" => TelemetryKind::Scalar,
            _ => {
                self.error(
                    kspan,
                    format!("unknown telemetry kind `{kind_name}`"),
                    Some("use `meter`, `scope`, `spectrum`, `curve`, `voices`, or `scalar`".into()),
                );
                TelemetryKind::Meter
            }
        };
        let mut len = 1u32;
        if self.eat(&TokenKind::LBracket) {
            len = self.expect_u32("telemetry length")?.0;
            self.expect(&TokenKind::RBracket, "`]`")?;
        }
        let mut display_name = humanize_ident(&name);
        let mut end = kspan;
        if self.eat(&TokenKind::LParen) {
            display_name = self.expect_str("telemetry label")?.0;
            end = self.expect(&TokenKind::RParen, "`)`")?;
        }
        let _ = self.eat(&TokenKind::Semi);
        Ok(TelemetryDecl {
            name,
            display_name,
            kind,
            len,
            span: start.merge(end),
        })
    }

    fn parse_state_block(&mut self) -> Result<Vec<FieldDecl>, ()> {
        self.expect(&TokenKind::State, "`state`")?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut fields = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            fields.push(self.parse_field_decl()?);
        }
        self.expect(&TokenKind::RBrace, "`}`")?;
        Ok(fields)
    }

    fn parse_field_decl(&mut self) -> Result<FieldDecl, ()> {
        let start = self.expect(&TokenKind::Let, "`let`")?;
        let (name, _) = self.expect_ident("field name")?;
        self.expect(&TokenKind::Colon, "`:`")?;
        let ty = self.parse_field_type()?;
        let init = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let end = self.expect(&TokenKind::Semi, "`;`")?;
        Ok(FieldDecl {
            name,
            ty,
            init,
            span: start.merge(end),
        })
    }

    fn parse_field_type(&mut self) -> Result<FieldType, ()> {
        if self.eat(&TokenKind::LBracket) {
            let (elem, span) = self.expect_ident("array element type")?;
            if elem != "f32" {
                self.error(
                    span,
                    format!("only `[f32; N]` arrays are supported, found `{elem}`"),
                    Some("use `[f32; N]`".into()),
                );
            }
            self.expect(&TokenKind::Semi, "`;`")?;
            let (len, _) = self.expect_u32("array length")?;
            self.expect(&TokenKind::RBracket, "`]`")?;
            return Ok(FieldType::ArrayF32(len));
        }

        let (ty, span) = self.expect_ident("field type")?;
        match ty.as_str() {
            "f32" => Ok(FieldType::F32),
            "i32" => Ok(FieldType::I32),
            "bool" => Ok(FieldType::Bool),
            "Svf" => Ok(FieldType::Dsp(DspType::Svf)),
            "OnePole" => Ok(FieldType::Dsp(DspType::OnePole)),
            "Biquad" => Ok(FieldType::Dsp(DspType::Biquad)),
            "Adsr" => Ok(FieldType::Dsp(DspType::Adsr)),
            "Smooth" => Ok(FieldType::Dsp(DspType::Smooth)),
            "EnvFollower" => Ok(FieldType::Dsp(DspType::EnvFollower)),
            "Delay" => {
                self.expect(&TokenKind::LParen, "`(`")?;
                let (cap, _) = self.expect_u32("delay capacity in samples")?;
                self.expect(&TokenKind::RParen, "`)`")?;
                Ok(FieldType::Dsp(DspType::Delay(cap)))
            }
            "Allpass" => {
                self.expect(&TokenKind::LParen, "`(`")?;
                let (cap, _) = self.expect_u32("allpass capacity in samples")?;
                self.expect(&TokenKind::RParen, "`)`")?;
                Ok(FieldType::Dsp(DspType::Allpass(cap)))
            }
            _ => {
                self.error(
                    span,
                    format!("unknown state/voice field type `{ty}`"),
                    Some("supported types: `f32`, `i32`, `bool`, `[f32; N]`, `Svf`, `OnePole`, `Biquad`, `Adsr`, `Smooth`, `EnvFollower`, `Delay(N)`, `Allpass(N)`".into()),
                );
                Err(())
            }
        }
    }

    fn parse_voice_block(&mut self) -> Result<VoiceBlock, ()> {
        let start = self.expect(&TokenKind::Voice, "`voice`")?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut fields = Vec::new();
        let mut on_note = None;
        let mut render = None;

        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            match self.cur().kind {
                TokenKind::Let => fields.push(self.parse_field_decl()?),
                TokenKind::Fn => {
                    let f = self.parse_fn()?;
                    match f.name.as_str() {
                        "render" => {
                            if render.is_some() {
                                self.error(f.span, "duplicate `render` function in `voice`", None);
                            } else {
                                render = Some(f);
                            }
                        }
                        "on_note" => {
                            if on_note.is_some() {
                                self.error(f.span, "duplicate `on_note` function in `voice`", None);
                            } else {
                                on_note = Some(f);
                            }
                        }
                        other => {
                            self.error(
                                f.span,
                                format!("unexpected function `{other}` inside `voice` block"),
                                Some("define `fn render(note: Note) -> (f32, f32)` (and optionally `fn on_note(note: Note)`) inside `voice`, and place general helpers at top level".into()),
                            );
                        }
                    }
                }
                _ => {
                    let tok = self.cur().clone();
                    self.error(
                        tok.span,
                        format!(
                            "expected `let` field or `fn render` inside `voice`, found `{}`",
                            describe_token(&tok.kind)
                        ),
                        None,
                    );
                    return Err(());
                }
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?;
        let span = start.merge(end);
        let Some(render) = render else {
            self.error(
                span,
                "`voice` block is missing `fn render(note: Note) -> (f32, f32)`",
                Some("add `fn render(note: Note) -> (f32, f32) { ... }`".into()),
            );
            return Err(());
        };
        Ok(VoiceBlock {
            fields,
            on_note,
            render,
            span,
        })
    }

    fn parse_fn(&mut self) -> Result<FnDecl, ()> {
        let start = self.expect(&TokenKind::Fn, "`fn`")?;
        let (name, _) = self.expect_ident("function name")?;
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut params = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.at_eof() {
            let (pname, pspan) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let ty = self.parse_value_type()?;
            params.push(FnParam {
                name: pname,
                ty,
                span: pspan,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`")?;
        let ret = if self.eat(&TokenKind::Arrow) {
            self.parse_value_type()?
        } else {
            ValueType::Unit
        };
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(FnDecl {
            name,
            params,
            ret,
            body,
            span,
        })
    }

    fn parse_value_type(&mut self) -> Result<ValueType, ()> {
        if self.eat(&TokenKind::LParen) {
            let first = self.parse_value_type()?;
            self.expect(&TokenKind::Comma, "`,`")?;
            let second = self.parse_value_type()?;
            let end = self.expect(&TokenKind::RParen, "`)`")?;
            if first != ValueType::F32 || second != ValueType::F32 {
                self.error(
                    end,
                    "only stereo `(f32, f32)` tuple types are supported",
                    Some("use `(f32, f32)`".into()),
                );
            }
            return Ok(ValueType::Stereo);
        }
        let (name, span) = self.expect_ident("type")?;
        match name.as_str() {
            "f32" => Ok(ValueType::F32),
            "i32" => Ok(ValueType::I32),
            "bool" => Ok(ValueType::Bool),
            "Note" => Ok(ValueType::Note),
            _ => {
                self.error(
                    span,
                    format!("unknown value type `{name}`"),
                    Some("supported types: `f32`, `i32`, `bool`, `(f32, f32)`, `Note`".into()),
                );
                Err(())
            }
        }
    }

    fn parse_tool(&mut self) -> Result<ToolDecl, ()> {
        let start = self.expect(&TokenKind::Tool, "`tool`")?;
        let (name, _) = self.expect_str("tool name")?;
        let description = if self.eat(&TokenKind::LParen) {
            let d = self.expect_str("tool description")?.0;
            self.expect(&TokenKind::RParen, "`)`")?;
            d
        } else {
            humanize_ident(&name)
        };
        let body = self.parse_block()?;
        Ok(ToolDecl {
            name,
            description,
            span: start.merge(body.span),
            body,
        })
    }

    fn parse_view(&mut self) -> Result<ViewDecl, ()> {
        let start = self.expect(&TokenKind::View, "`view`")?;
        let (id, _) = self.expect_str("view id")?;
        let title = if self.eat(&TokenKind::LParen) {
            let t = self.expect_str("view title")?.0;
            self.expect(&TokenKind::RParen, "`)`")?;
            t
        } else {
            humanize_ident(&id)
        };
        let lbrace = self.expect(&TokenKind::LBrace, "`{`")?;
        let mut items = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            items.push(self.parse_view_stmt()?);
            let _ = self.eat(&TokenKind::Semi);
            let _ = self.eat(&TokenKind::Comma);
        }
        let rbrace = self.expect(&TokenKind::RBrace, "`}`")?;
        let root = if items.len() == 1 {
            items.into_iter().next().unwrap()
        } else {
            ViewStmt::Col {
                gap: 8.0,
                children: items,
                span: lbrace.merge(rbrace),
            }
        };
        Ok(ViewDecl {
            id,
            title,
            root,
            span: start.merge(rbrace),
        })
    }

    fn parse_view_children(&mut self) -> Result<(Vec<ViewStmt>, Span), ()> {
        let start = self.expect(&TokenKind::LBrace, "`{`")?;
        let mut children = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            children.push(self.parse_view_stmt()?);
            let _ = self.eat(&TokenKind::Semi);
            let _ = self.eat(&TokenKind::Comma);
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?;
        Ok((children, start.merge(end)))
    }

    fn parse_view_stmt(&mut self) -> Result<ViewStmt, ()> {
        let (kw, span) = self.expect_ident("view element")?;
        match kw.as_str() {
            "row" => {
                let (children, cspan) = self.parse_view_children()?;
                Ok(ViewStmt::Row {
                    gap: 8.0,
                    children,
                    span: span.merge(cspan),
                })
            }
            "col" => {
                let (children, cspan) = self.parse_view_children()?;
                Ok(ViewStmt::Col {
                    gap: 8.0,
                    children,
                    span: span.merge(cspan),
                })
            }
            "grid" => {
                let mut cols = 2u32;
                if self.eat(&TokenKind::LParen) {
                    cols = self.expect_u32("grid columns")?.0.max(1);
                    self.expect(&TokenKind::RParen, "`)`")?;
                }
                let (children, cspan) = self.parse_view_children()?;
                Ok(ViewStmt::Grid {
                    cols,
                    gap: 8.0,
                    children,
                    span: span.merge(cspan),
                })
            }
            "group" => {
                let (title, _) = self.expect_str("group title")?;
                let (children, cspan) = self.parse_view_children()?;
                Ok(ViewStmt::Group {
                    title,
                    children,
                    span: span.merge(cspan),
                })
            }
            "knob" | "fader" | "toggle" | "select" => {
                let (param, pspan) = self.expect_ident("parameter name")?;
                let label = if let TokenKind::Str(s) = self.cur().kind.clone() {
                    self.advance();
                    Some(s)
                } else {
                    None
                };
                let s = span.merge(pspan);
                Ok(match kw.as_str() {
                    "knob" => ViewStmt::Knob {
                        param,
                        label,
                        span: s,
                    },
                    "fader" => ViewStmt::Fader {
                        param,
                        label,
                        span: s,
                    },
                    "toggle" => ViewStmt::Toggle {
                        param,
                        label,
                        span: s,
                    },
                    _ => ViewStmt::Select {
                        param,
                        label,
                        span: s,
                    },
                })
            }
            "meter" | "scope" => {
                let (telemetry, tspan) = self.expect_ident("telemetry name")?;
                let label = if let TokenKind::Str(s) = self.cur().kind.clone() {
                    self.advance();
                    Some(s)
                } else {
                    None
                };
                let s = span.merge(tspan);
                Ok(if kw == "meter" {
                    ViewStmt::Meter {
                        telemetry,
                        label,
                        span: s,
                    }
                } else {
                    ViewStmt::Scope {
                        telemetry,
                        label,
                        span: s,
                    }
                })
            }
            "button" => {
                let (tool, tspan) = self.expect_str("tool name")?;
                let label = if let TokenKind::Str(s) = self.cur().kind.clone() {
                    self.advance();
                    s
                } else {
                    humanize_ident(&tool)
                };
                Ok(ViewStmt::Button {
                    tool,
                    label,
                    span: span.merge(tspan),
                })
            }
            "label" => {
                let (text, tspan) = self.expect_str("label text")?;
                Ok(ViewStmt::Label {
                    text,
                    span: span.merge(tspan),
                })
            }
            "spacer" => {
                let size = if self.eat(&TokenKind::LParen) {
                    let s = self.parse_signed_number()?.0 as f32;
                    self.expect(&TokenKind::RParen, "`)`")?;
                    s
                } else {
                    8.0
                };
                Ok(ViewStmt::Spacer { size, span })
            }
            _ => {
                self.error(
                    span,
                    format!("unknown view element `{kw}`"),
                    Some("supported elements: row, col, grid, group, knob, fader, toggle, select, meter, scope, button, label, spacer".into()),
                );
                Err(())
            }
        }
    }

    fn parse_block(&mut self) -> Result<Block, ()> {
        let start = self.expect(&TokenKind::LBrace, "`{`")?;
        let mut stmts = Vec::new();
        let mut tail = None;

        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            match self.cur().kind {
                TokenKind::Let => stmts.push(self.parse_let_stmt()?),
                TokenKind::If => {
                    // Disambiguate `if` statement vs trailing `if` expression!
                    let stmt = self.parse_if_or_tail()?;
                    match stmt {
                        IfParsed::Stmt(s) => stmts.push(s),
                        IfParsed::Tail(e) => {
                            tail = Some(Box::new(e));
                            break;
                        }
                    }
                }
                TokenKind::For => stmts.push(self.parse_for_stmt()?),
                TokenKind::Return => stmts.push(self.parse_return_stmt()?),
                TokenKind::Emit => stmts.push(self.parse_emit_stmt()?),
                TokenKind::Semi => {
                    self.advance();
                }
                _ => {
                    // Check assignment: `ident (= | += | -= | *= | /=) expr;`
                    // or index assignment: `ident [ expr ] (= | += | -= | *= | /=) expr;`
                    if let Some(assign) = self.try_parse_assign()? {
                        stmts.push(assign);
                    } else {
                        let expr = self.parse_expr()?;
                        if self.eat(&TokenKind::Semi) {
                            stmts.push(Stmt::Expr {
                                span: expr.span,
                                expr,
                            });
                        } else if self.check(&TokenKind::RBrace) {
                            tail = Some(Box::new(expr));
                            break;
                        } else {
                            let tok = self.cur().clone();
                            self.error(
                                tok.span,
                                format!(
                                    "expected `;` or `}}` after expression, found `{}`",
                                    describe_token(&tok.kind)
                                ),
                                Some("add `;` at the end of the statement".into()),
                            );
                            return Err(());
                        }
                    }
                }
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`")?;
        Ok(Block {
            stmts,
            tail,
            span: start.merge(end),
        })
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Let, "`let`")?;
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_value_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "`=`")?;
        let value = self.parse_expr()?;
        let end = self.expect(&TokenKind::Semi, "`;`")?;
        Ok(Stmt::Let {
            name,
            ty,
            value,
            span: start.merge(end),
        })
    }

    fn try_parse_assign(&mut self) -> Result<Option<Stmt>, ()> {
        if !matches!(self.cur().kind, TokenKind::Ident(_)) {
            return Ok(None);
        }
        let saved = self.pos;
        let (name, start) = self.expect_ident("identifier")?;
        if let Some(op) = self.eat_assign_op() {
            let value = self.parse_expr()?;
            let end = self.expect(&TokenKind::Semi, "`;`")?;
            return Ok(Some(Stmt::Assign {
                name,
                op,
                value,
                span: start.merge(end),
            }));
        }
        if self.eat(&TokenKind::LBracket) {
            let index = self.parse_expr()?;
            if self.eat(&TokenKind::RBracket) {
                if let Some(op) = self.eat_assign_op() {
                    let value = self.parse_expr()?;
                    let end = self.expect(&TokenKind::Semi, "`;`")?;
                    return Ok(Some(Stmt::IndexAssign {
                        name,
                        index,
                        op,
                        value,
                        span: start.merge(end),
                    }));
                }
            }
        }
        self.pos = saved;
        Ok(None)
    }

    fn eat_assign_op(&mut self) -> Option<AssignOp> {
        let op = match self.cur().kind {
            TokenKind::Eq => AssignOp::Assign,
            TokenKind::PlusEq => AssignOp::Add,
            TokenKind::MinusEq => AssignOp::Sub,
            TokenKind::StarEq => AssignOp::Mul,
            TokenKind::SlashEq => AssignOp::Div,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn parse_if_or_tail(&mut self) -> Result<IfParsed, ()> {
        let start = self.expect(&TokenKind::If, "`if`")?;
        let cond = self.parse_expr()?;
        let then_block = self.parse_block()?;
        let mut end = then_block.span;
        let else_block = if self.eat(&TokenKind::Else) {
            if self.check(&TokenKind::If) {
                match self.parse_if_or_tail()? {
                    IfParsed::Stmt(nested) => {
                        let s = match &nested {
                            Stmt::If { span, .. } => *span,
                            _ => end,
                        };
                        end = s;
                        Some(Block {
                            stmts: vec![nested],
                            tail: None,
                            span: s,
                        })
                    }
                    IfParsed::Tail(expr) => {
                        let s = expr.span;
                        end = s;
                        Some(Block {
                            stmts: vec![],
                            tail: Some(Box::new(expr)),
                            span: s,
                        })
                    }
                }
            } else {
                let eb = self.parse_block()?;
                end = eb.span;
                Some(eb)
            }
        } else {
            None
        };

        // If followed directly by `}` and both branches are pure single-expression
        // blocks, treat as a value-producing trailing `if` expression!
        if self.check(&TokenKind::RBrace) {
            let can_collapse = then_block.stmts.is_empty()
                && then_block.tail.is_some()
                && else_block
                    .as_ref()
                    .is_some_and(|eb| eb.stmts.is_empty() && eb.tail.is_some());
            if can_collapse {
                if let (Some(then_expr), Some(eb)) = (then_block.tail, else_block) {
                    if let Some(else_expr) = eb.tail {
                        return Ok(IfParsed::Tail(Expr {
                            kind: ExprKind::IfExpr {
                                cond: Box::new(cond),
                                then_branch: then_expr,
                                else_branch: else_expr,
                            },
                            span: start.merge(end),
                        }));
                    }
                }
                unreachable!()
            }
        }

        Ok(IfParsed::Stmt(Stmt::If {
            cond,
            then_block,
            else_block,
            span: start.merge(end),
        }))
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::For, "`for`")?;
        let (var, _) = self.expect_ident("loop variable")?;
        self.expect(&TokenKind::In, "`in`")?;
        let lo = self.parse_expr()?;
        self.expect(&TokenKind::DotDot, "`..`")?;
        let hi = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::For {
            var,
            start: lo,
            end: hi,
            span: start.merge(body.span),
            body,
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Return, "`return`")?;
        let value = if self.check(&TokenKind::Semi) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        let end = self.expect(&TokenKind::Semi, "`;`")?;
        Ok(Stmt::Return {
            value,
            span: start.merge(end),
        })
    }

    fn parse_emit_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Emit, "`emit`")?;
        self.expect(&TokenKind::LParen, "`(`")?;
        let (target, _) = self.expect_ident("telemetry name")?;
        let mut values = Vec::new();
        while self.eat(&TokenKind::Comma) {
            if self.check(&TokenKind::RParen) {
                break;
            }
            values.push(self.parse_expr()?);
        }
        self.expect(&TokenKind::RParen, "`)`")?;
        let end = self.expect(&TokenKind::Semi, "`;`")?;
        Ok(Stmt::Emit {
            target,
            values,
            span: start.merge(end),
        })
    }

    // --- Precedence-climbing expression parser ---
    fn parse_expr(&mut self) -> Result<Expr, ()> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_and()?;
        while self.eat(&TokenKind::OrOr) {
            let right = self.parse_and()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_equality()?;
        while self.eat(&TokenKind::AndAnd) {
            let right = self.parse_equality()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.cur().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                _ => break,
            };
            self.advance();
            let right = self.parse_comparison()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_term()?;
        loop {
            let op = match self.cur().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::LtEq => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::GtEq => BinOp::Ge,
                _ => break,
            };
            self.advance();
            let right = self.parse_term()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match self.cur().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_factor()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, ()> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.cur().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Rem,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ()> {
        match self.cur().kind {
            TokenKind::Minus => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, ()> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&TokenKind::Dot) {
                let (field, fspan) = self.expect_ident("field or method name")?;
                if self.eat(&TokenKind::LParen) {
                    let args = self.parse_call_args()?;
                    let end = self.expect(&TokenKind::RParen, "`)`")?;
                    let target_name = match expr.kind {
                        ExprKind::Ident(name) => name,
                        _ => {
                            self.error(
                                expr.span,
                                "method calls are only supported on named DSP state fields",
                                None,
                            );
                            return Err(());
                        }
                    };
                    expr = Expr {
                        span: expr.span.merge(end),
                        kind: ExprKind::MethodCall {
                            target: target_name,
                            method: field,
                            args,
                        },
                    };
                } else {
                    expr = Expr {
                        span: expr.span.merge(fspan),
                        kind: ExprKind::Field {
                            target: Box::new(expr),
                            field,
                        },
                    };
                }
            } else if self.eat(&TokenKind::LBracket) {
                let index = self.parse_expr()?;
                let end = self.expect(&TokenKind::RBracket, "`]`")?;
                let target_name = match expr.kind {
                    ExprKind::Ident(name) => name,
                    _ => {
                        self.error(
                            expr.span,
                            "indexing is only supported on named state/voice arrays",
                            None,
                        );
                        return Err(());
                    }
                };
                expr = Expr {
                    span: expr.span.merge(end),
                    kind: ExprKind::Index {
                        target: target_name,
                        index: Box::new(index),
                    },
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_call_args(&mut self) -> Result<Vec<Expr>, ()> {
        let mut args = Vec::new();
        while !self.check(&TokenKind::RParen) && !self.at_eof() {
            args.push(self.parse_expr()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(args)
    }

    fn parse_primary(&mut self) -> Result<Expr, ()> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Float(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Float(v),
                    span: tok.span,
                })
            }
            TokenKind::Int(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Int(v),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(false),
                    span: tok.span,
                })
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Str(s),
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                if self.eat(&TokenKind::LParen) {
                    let args = self.parse_call_args()?;
                    let end = self.expect(&TokenKind::RParen, "`)`")?;
                    Ok(Expr {
                        kind: ExprKind::Call { callee: name, args },
                        span: tok.span.merge(end),
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            TokenKind::LParen => {
                self.advance();
                let first = self.parse_expr()?;
                if self.eat(&TokenKind::Comma) {
                    let second = self.parse_expr()?;
                    let _ = self.eat(&TokenKind::Comma);
                    let end = self.expect(&TokenKind::RParen, "`)`")?;
                    Ok(Expr {
                        kind: ExprKind::Tuple(Box::new(first), Box::new(second)),
                        span: tok.span.merge(end),
                    })
                } else {
                    let end = self.expect(&TokenKind::RParen, "`)`")?;
                    Ok(Expr {
                        kind: first.kind,
                        span: tok.span.merge(end),
                    })
                }
            }
            TokenKind::If => {
                self.advance();
                let cond = self.parse_expr()?;
                self.expect(&TokenKind::LBrace, "`{`")?;
                let then_branch = self.parse_expr()?;
                self.expect(&TokenKind::RBrace, "`}`")?;
                self.expect(&TokenKind::Else, "`else`")?;
                self.expect(&TokenKind::LBrace, "`{`")?;
                let else_branch = self.parse_expr()?;
                let end = self.expect(&TokenKind::RBrace, "`}`")?;
                Ok(Expr {
                    kind: ExprKind::IfExpr {
                        cond: Box::new(cond),
                        then_branch: Box::new(then_branch),
                        else_branch: Box::new(else_branch),
                    },
                    span: tok.span.merge(end),
                })
            }
            _ => {
                self.error(
                    tok.span,
                    format!("expected expression, found `{}`", describe_token(&tok.kind)),
                    None,
                );
                Err(())
            }
        }
    }
}

enum IfParsed {
    Stmt(Stmt),
    Tail(Expr),
}

fn describe_token(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Plugin => "plugin".into(),
        TokenKind::Param => "param".into(),
        TokenKind::Telemetry => "telemetry".into(),
        TokenKind::State => "state".into(),
        TokenKind::Voice => "voice".into(),
        TokenKind::Fn => "fn".into(),
        TokenKind::Tool => "tool".into(),
        TokenKind::View => "view".into(),
        TokenKind::Let => "let".into(),
        TokenKind::If => "if".into(),
        TokenKind::Else => "else".into(),
        TokenKind::For => "for".into(),
        TokenKind::In => "in".into(),
        TokenKind::Return => "return".into(),
        TokenKind::Emit => "emit".into(),
        TokenKind::True => "true".into(),
        TokenKind::False => "false".into(),
        TokenKind::Ident(s) => s.clone(),
        TokenKind::Int(n) => n.to_string(),
        TokenKind::Float(v) => v.to_string(),
        TokenKind::Str(s) => format!("\"{s}\""),
        TokenKind::LBrace => "{".into(),
        TokenKind::RBrace => "}".into(),
        TokenKind::LParen => "(".into(),
        TokenKind::RParen => ")".into(),
        TokenKind::LBracket => "[".into(),
        TokenKind::RBracket => "]".into(),
        TokenKind::Comma => ",".into(),
        TokenKind::Semi => ";".into(),
        TokenKind::Colon => ":".into(),
        TokenKind::Dot => ".".into(),
        TokenKind::DotDot => "..".into(),
        TokenKind::Arrow => "->".into(),
        TokenKind::Eq => "=".into(),
        TokenKind::PlusEq => "+=".into(),
        TokenKind::MinusEq => "-=".into(),
        TokenKind::StarEq => "*=".into(),
        TokenKind::SlashEq => "/=".into(),
        TokenKind::EqEq => "==".into(),
        TokenKind::BangEq => "!=".into(),
        TokenKind::Lt => "<".into(),
        TokenKind::LtEq => "<=".into(),
        TokenKind::Gt => ">".into(),
        TokenKind::GtEq => ">=".into(),
        TokenKind::Plus => "+".into(),
        TokenKind::Minus => "-".into(),
        TokenKind::Star => "*".into(),
        TokenKind::Slash => "/".into(),
        TokenKind::Percent => "%".into(),
        TokenKind::AndAnd => "&&".into(),
        TokenKind::OrOr => "||".into(),
        TokenKind::Bang => "!".into(),
        TokenKind::Eof => "end of file".into(),
    }
}

fn humanize_ident(ident: &str) -> String {
    ident
        .split('_')
        .filter(|s| !s.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn slug_id(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "org.pact.untitled".into()
    } else {
        format!("org.pact.{trimmed}")
    }
}
