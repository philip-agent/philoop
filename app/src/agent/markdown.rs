//! The agent's replies arrive as Markdown, as Codex and Gemini write them.
//! Render what their answers use: headings, paragraphs, lists, quotes,
//! tables, rules, code, bold, italic, strikethrough and links. A line break
//! stays a line break, as in chat apps. Anything else shows as written.
use super::*;
use eframe::egui::text::LayoutJob;

#[derive(Debug, PartialEq)]
enum Block {
    Heading(usize, String),
    Lines(String),
    Item(usize, String, String),
    Quote(String),
    Code(String),
    Table(Vec<Vec<String>>),
    Rule,
}

fn heading(line: &str) -> Option<Block> {
    let level = line.chars().take_while(|&c| c == '#').count();
    let text = line[level..].strip_prefix(' ')?;
    (1..=6)
        .contains(&level)
        .then(|| Block::Heading(level, text.trim().trim_end_matches('#').trim().into()))
}

fn rule(line: &str) -> bool {
    let marks: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    marks.len() >= 3
        && ['-', '*', '_']
            .iter()
            .any(|&m| marks.chars().all(|c| c == m))
}

// A bullet or numbered list item: its marker and text.
fn item(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|m| line.strip_prefix(m)) {
        return Some(("•".into(), rest));
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = line[digits..]
        .strip_prefix(". ")
        .or_else(|| line[digits..].strip_prefix(") "))?;
    (1..=9)
        .contains(&digits)
        .then(|| (format!("{}.", &line[..digits]), rest))
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|c| c.trim().to_owned()).collect()
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut para: Vec<&str> = vec![];
    let flush = |para: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Lines(para.join("\n")));
            para.clear();
        }
    };
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(fence) = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f)) {
            flush(&mut para, &mut out);
            let code: Vec<&str> = lines
                .by_ref()
                .take_while(|l| !l.trim_start().starts_with(fence))
                .collect();
            out.push(Block::Code(code.join("\n")));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut out);
            continue;
        }
        if let Some(h) = heading(trimmed) {
            flush(&mut para, &mut out);
            out.push(h);
        } else if rule(trimmed) {
            flush(&mut para, &mut out);
            out.push(Block::Rule);
        } else if let Some(quote) = trimmed.strip_prefix('>') {
            flush(&mut para, &mut out);
            let quote = quote.strip_prefix(' ').unwrap_or(quote);
            match out.last_mut() {
                Some(Block::Quote(q)) => {
                    q.push('\n');
                    q.push_str(quote);
                }
                _ => out.push(Block::Quote(quote.into())),
            }
        } else if trimmed.starts_with('|') {
            flush(&mut para, &mut out);
            let mut rows = vec![cells(trimmed)];
            while let Some(next) = lines.next_if(|l| l.trim_start().starts_with('|')) {
                rows.push(cells(next));
            }
            // The row of dashes only sets alignment.
            rows.retain(|r| {
                !r.iter().all(|c| {
                    let c = c.trim_matches(':');
                    !c.is_empty() && c.chars().all(|ch| ch == '-')
                })
            });
            out.push(Block::Table(rows));
        } else if let Some((marker, rest)) = item(trimmed) {
            flush(&mut para, &mut out);
            out.push(Block::Item(indent / 2, marker, rest.into()));
        } else if let (true, Some(Block::Item(_, _, text))) =
            (para.is_empty() && indent > 0, out.last_mut())
        {
            // An indented line continues the item above it.
            text.push('\n');
            text.push_str(trimmed);
        } else {
            para.push(line.trim());
        }
    }
    flush(&mut para, &mut out);
    out
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: bool,
    quiet: bool,
}

fn at(chars: &[char], i: usize, delim: &str) -> bool {
    delim
        .chars()
        .enumerate()
        .all(|(k, d)| chars.get(i + k) == Some(&d))
}

// Emphasis opens before text and closes after it. Underscores never
// mark emphasis inside a word, so names like audio_note stay intact.
fn opens(chars: &[char], i: usize, delim: &str) -> bool {
    let next = chars.get(i + delim.len());
    let prev = i.checked_sub(1).map(|j| chars[j]);
    next.is_some_and(|c| !c.is_whitespace())
        && !(delim.starts_with('_') && prev.is_some_and(char::is_alphanumeric))
}
fn closes(chars: &[char], i: usize, delim: &str) -> bool {
    let next = chars.get(i + delim.len());
    let prev = i.checked_sub(1).map(|j| chars[j]);
    prev.is_some_and(|c| !c.is_whitespace())
        && !(delim.starts_with('_') && next.is_some_and(|c| c.is_alphanumeric()))
        // A single star or underscore is not half of a double one.
        && !(delim.len() == 1 && (at(chars, i + 1, delim) || (i > 0 && chars[i - 1] == chars[i])))
}
fn closer(chars: &[char], from: usize, delim: &str) -> bool {
    (from..chars.len()).any(|j| at(chars, j, delim) && closes(chars, j, delim))
}

fn spans(text: &str) -> Vec<(String, Style)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<(String, Style)> = vec![];
    let push = |out: &mut Vec<(String, Style)>, text: &str, style: Style| match out.last_mut() {
        Some((t, s)) if *s == style => t.push_str(text),
        _ => out.push((text.into(), style)),
    };
    let mut style = Style::default();
    let mut i = 0;
    'scan: while i < chars.len() {
        let c = chars[i];
        if c == '\\' && chars.get(i + 1).is_some_and(char::is_ascii_punctuation) {
            push(&mut out, &chars[i + 1].to_string(), style);
            i += 2;
            continue;
        }
        if c == '`' {
            let run = chars[i..].iter().take_while(|&&x| x == '`').count();
            let fence: String = "`".repeat(run);
            let end = (i + run..chars.len()).find(|&j| {
                at(&chars, j, &fence) && chars.get(j + run) != Some(&'`') && chars[j - 1] != '`'
            });
            if let Some(end) = end {
                let code: String = chars[i + run..end].iter().collect();
                let code = if code.trim().is_empty() {
                    &code
                } else {
                    code.trim()
                };
                push(
                    &mut out,
                    code,
                    Style {
                        code: true,
                        ..style
                    },
                );
                i = end + run;
            } else {
                push(&mut out, &fence, style);
                i += run;
            }
            continue;
        }
        if c == '[' {
            let label = (i + 1..chars.len()).find(|&j| chars[j] == ']');
            if let Some(l) = label.filter(|&l| chars.get(l + 1) == Some(&'(')) {
                if let Some(r) = (l + 2..chars.len()).find(|&j| chars[j] == ')') {
                    let name: String = chars[i + 1..l].iter().collect();
                    let url: String = chars[l + 2..r].iter().collect();
                    for (text, part) in spans(&name) {
                        push(&mut out, &text, Style { link: true, ..part });
                    }
                    if url != name {
                        push(
                            &mut out,
                            &format!(" ({url})"),
                            Style {
                                quiet: true,
                                ..style
                            },
                        );
                    }
                    i = r + 1;
                    continue;
                }
            }
        }
        for delim in ["***", "___", "**", "__", "~~", "*", "_"] {
            if !at(&chars, i, delim) {
                continue;
            }
            let n = delim.len();
            let on = match delim {
                "***" | "___" => style.bold && style.italic,
                "**" | "__" => style.bold,
                "~~" => style.strike,
                _ => style.italic,
            };
            let toggle = if on {
                closes(&chars, i, delim)
            } else {
                opens(&chars, i, delim) && closer(&chars, i + n, delim)
            };
            if toggle {
                match delim {
                    "***" | "___" => {
                        style.bold = !on;
                        style.italic = !on;
                    }
                    "**" | "__" => style.bold = !on,
                    "~~" => style.strike = !on,
                    _ => style.italic = !on,
                }
                i += n;
                continue 'scan;
            }
        }
        push(&mut out, &c.to_string(), style);
        i += 1;
    }
    out
}

fn job(text: &str, size: f32, color: Color32, strong_all: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (part, style) in spans(text) {
        let font_id = if style.code {
            FontId::monospace(size - 1.)
        } else if style.bold || strong_all {
            strong(size)
        } else {
            FontId::proportional(size)
        };
        let ink = if style.quiet {
            QUIET
        } else if style.link {
            ACCENT
        } else {
            color
        };
        let mut format = TextFormat {
            font_id,
            color: ink,
            italics: style.italic,
            ..Default::default()
        };
        if style.code {
            format.background = rgb(0x2c2d33);
        }
        if style.strike {
            format.strikethrough = Stroke::new(1_f32, ink);
        }
        if style.link {
            format.underline = Stroke::new(1_f32, ink);
        }
        job.append(&part, 0., format);
    }
    job
}

/// Lay out a reply's Markdown in the current width.
pub(super) fn show(ui: &mut Ui, text: &str, id: impl std::hash::Hash + Copy) {
    for (n, block) in blocks(text).into_iter().enumerate() {
        if n > 0 {
            ui.add_space(4.);
        }
        match block {
            Block::Heading(level, t) => {
                let size = [18., 16., 15.].get(level - 1).copied().unwrap_or(14.);
                ui.label(job(&t, size, WHITE, true));
            }
            Block::Lines(t) => {
                ui.label(job(&t, 14., WHITE, false));
            }
            Block::Item(depth, marker, t) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(depth as f32 * 14.);
                    ui.label(RichText::new(marker).color(QUIET));
                    ui.vertical(|ui| {
                        ui.label(job(&t, 14., WHITE, false));
                    });
                });
            }
            Block::Quote(t) => {
                // egui draws the quote's left rule for an indent.
                ui.indent((id, "quote", n), |ui| {
                    ui.label(job(&t, 14., QUIET, false));
                });
            }
            Block::Code(code) => {
                Frame::NONE
                    .fill(rgb(0x2c2d33))
                    .corner_radius(6)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(code).monospace().size(12.).color(WHITE));
                    });
            }
            Block::Table(rows) => {
                ScrollArea::horizontal()
                    .id_salt((id, "table", n))
                    .show(ui, |ui| {
                        Grid::new((id, "grid", n)).striped(true).show(ui, |ui| {
                            for (r, row) in rows.iter().enumerate() {
                                for cell in row {
                                    ui.label(job(cell, 13., WHITE, r == 0));
                                }
                                ui.end_row();
                            }
                        });
                    });
            }
            Block::Rule => {
                ui.separator();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> String {
        spans(text).into_iter().map(|(t, _)| t).collect()
    }
    fn styled(text: &str) -> Vec<(String, Style)> {
        spans(text)
    }
    fn bold(t: &str) -> (String, Style) {
        (
            t.into(),
            Style {
                bold: true,
                ..Default::default()
            },
        )
    }
    fn normal(t: &str) -> (String, Style) {
        (t.into(), Style::default())
    }

    #[test]
    fn inline_marks_become_styles_and_leave_names_and_stray_marks_alone() {
        assert_eq!(
            styled("Set **Bass Synth** to 900 Hz"),
            [normal("Set "), bold("Bass Synth"), normal(" to 900 Hz")]
        );
        assert_eq!(plain("*soft* and _warm_ attack"), "soft and warm attack");
        assert!(styled("*soft*")[0].1.italic);
        assert_eq!(plain("***both*** done"), "both done");
        let both = styled("***both***")[0].1;
        assert!(both.bold && both.italic);
        // Code is literal. Underscores inside names and lone marks stay.
        assert_eq!(
            styled("call `audio_note` with **number**")[1],
            (
                "audio_note".into(),
                Style {
                    code: true,
                    ..Default::default()
                }
            )
        );
        assert_eq!(
            plain("snake_case_name and 2 * 3 * 4"),
            "snake_case_name and 2 * 3 * 4"
        );
        assert_eq!(
            plain("a ** b and an open **mark"),
            "a ** b and an open **mark"
        );
        assert_eq!(plain("\\*not italic\\*"), "*not italic*");
        assert_eq!(plain("`` a ` b ``"), "a ` b");
        assert!(styled("~~old~~ new")[0].1.strike);
        assert_eq!(
            plain("[Philoop docs](https://example.com/docs)"),
            "Philoop docs (https://example.com/docs)"
        );
        assert!(styled("[here](here)")[0].1.link);
        assert_eq!(plain("[here](here)"), "here");
        assert_eq!(plain("**Bold**\nnext line"), "Bold\nnext line");
    }

    #[test]
    fn blocks_follow_the_shapes_agents_write() {
        let reply = "# Changes\n\nI lowered the **cutoff**.\nThe attack is softer.\n\n\
            - Bass: 900 Hz\n  and a longer release\n  - nested\n2. Second step\n\n\
            > Listen to bars 3-4\n> before and after\n\n---\n\
            | Control | Before | After |\n|:--|--:|---|\n| Cutoff | 2.4 kHz | 900 Hz |\n\n\
            ```rust\nlet x = **not bold**;\n```\nDone";
        assert_eq!(
            blocks(reply),
            [
                Block::Heading(1, "Changes".into()),
                Block::Lines("I lowered the **cutoff**.\nThe attack is softer.".into()),
                Block::Item(0, "•".into(), "Bass: 900 Hz\nand a longer release".into()),
                Block::Item(1, "•".into(), "nested".into()),
                Block::Item(0, "2.".into(), "Second step".into()),
                Block::Quote("Listen to bars 3-4\nbefore and after".into()),
                Block::Rule,
                Block::Table(vec![
                    vec!["Control".into(), "Before".into(), "After".into()],
                    vec!["Cutoff".into(), "2.4 kHz".into(), "900 Hz".into()],
                ]),
                Block::Code("let x = **not bold**;".into()),
                Block::Lines("Done".into()),
            ]
        );
        assert_eq!(blocks("#hashtag"), [Block::Lines("#hashtag".into())]);
        assert_eq!(blocks("Plain\ntext"), [Block::Lines("Plain\ntext".into())]);
    }
}
