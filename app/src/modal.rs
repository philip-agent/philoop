//! Shared modal dialog widget for Philoop.
//!
//! Every foreground dialog renders through [`Modal`] so backdrop scrims,
//! click-outside dismissal, header close (`×`), Escape handling, popup-first
//! layering and visual chrome stay identical across the whole app.
use crate::style::*;
use eframe::egui::*;
use egui_phosphor::regular as ph;

#[derive(Clone, Copy, Default)]
struct Lifecycle {
    open_pass: u64,
    last_pass: u64,
    press_had_popup: bool,
}

/// Result of showing a [`Modal`].
pub(crate) struct ModalResponse<R> {
    pub(crate) inner: R,
    /// True when the musician dismissed the modal via the backdrop, header `×`
    /// button or Escape (with no inner popup open).
    pub(crate) dismissed: bool,
}

/// Shared modal dialog builder.
pub(crate) struct Modal {
    id: Id,
    title: String,
    width: Option<f32>,
    min_width: Option<f32>,
    max_height: Option<f32>,
    anchor: (Align2, Vec2),
    vscroll: bool,
    dismissible: bool,
    dim: bool,
    disable_body: bool,
}

impl Modal {
    pub(crate) fn new(id: impl Into<Id>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            width: None,
            min_width: None,
            max_height: None,
            anchor: (Align2::CENTER_CENTER, Vec2::ZERO),
            vscroll: false,
            dismissible: true,
            dim: true,
            disable_body: false,
        }
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub(crate) fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = Some(min_width);
        self
    }

    pub(crate) fn max_height(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height);
        self
    }

    pub(crate) fn anchor(mut self, align: Align2, offset: Vec2) -> Self {
        self.anchor = (align, offset);
        self
    }

    pub(crate) fn vscroll(mut self, vscroll: bool) -> Self {
        self.vscroll = vscroll;
        self
    }

    pub(crate) fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    pub(crate) fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    pub(crate) fn disable_body(mut self, disable_body: bool) -> Self {
        self.disable_body = disable_body;
        self
    }

    /// Show the modal, returning its body result and whether it was dismissed.
    pub(crate) fn show<R>(
        self,
        ctx: &Context,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> ModalResponse<R> {
        let pass = ctx.cumulative_pass_nr();
        let state_id = self.id.with("modal-lifecycle");
        let had_popup = ctx.memory(|m| m.any_popup_open());
        let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());

        let mut life = ctx
            .data(|d| d.get_temp::<Lifecycle>(state_id))
            .filter(|prev| prev.last_pass == pass || prev.last_pass + 1 == pass)
            .unwrap_or(Lifecycle {
                open_pass: pass,
                last_pass: pass,
                press_had_popup: false,
            });
        life.last_pass = pass;
        if primary_pressed {
            life.press_had_popup = had_popup;
        }
        let opened_this_frame = life.open_pass == pass;
        let press_had_popup = life.press_had_popup;

        // 1. Render through egui's single-layer Modal so the backdrop scrim,
        // card click-blocker, and modal focus-trapping share one layer without
        // competing with foreground popups or disabled widgets inside the card.
        let screen = ctx.screen_rect();
        let mut close_clicked = false;
        let card_frame = Frame::new()
            .fill(HEADER)
            .stroke(Stroke::new(1_f32, rgb(0x3a3b42)))
            .corner_radius(10)
            .inner_margin(Margin::same(16))
            .shadow(Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(140),
            });
        let max_h = self
            .max_height
            .unwrap_or_else(|| (screen.height() - 100.).max(260.));

        let area = eframe::egui::Modal::default_area(self.id)
            .anchor(self.anchor.0, self.anchor.1)
            .constrain(true);
        let backdrop_color = if self.dim {
            Color32::from_black_alpha(120)
        } else {
            Color32::TRANSPARENT
        };

        let modal_resp = eframe::egui::Modal::new(self.id)
            .area(area)
            .frame(card_frame)
            .backdrop_color(backdrop_color)
            .show(ctx, |ui| {
                if let Some(w) = self.width {
                    ui.set_width(w);
                } else if let Some(min_w) = self.min_width {
                    ui.set_min_width(min_w);
                }
                ui.set_max_height(max_h);

                // Uniform header: left-aligned bold title + right-aligned ×.
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.title).font(strong(16.)).color(WHITE));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r, resp) = ui.allocate_exact_size(vec2(22., 22.), Sense::click());
                        let resp = if self.dismissible {
                            resp.on_hover_cursor(CursorIcon::PointingHand)
                        } else {
                            resp
                        };
                        let p = ui.painter();
                        if self.dismissible && resp.hovered() {
                            p.block(r, 5, LINE);
                        }
                        p.label(
                            r.center(),
                            Align2::CENTER_CENTER,
                            ph::X,
                            14.,
                            if !self.dismissible {
                                LINE
                            } else if resp.hovered() {
                                WHITE
                            } else {
                                QUIET
                            },
                        );
                        if self.dismissible && resp.clicked() {
                            close_clicked = true;
                        }
                    });
                });
                ui.add_space(12.);

                let run_body = |ui: &mut Ui| {
                    if self.disable_body {
                        ui.disable();
                        ctx.request_repaint();
                    }
                    add_contents(ui)
                };

                if self.vscroll {
                    let scroll_h = (max_h - 68.).max(160.);
                    ScrollArea::vertical()
                        .id_salt(self.id.with("scroll"))
                        .max_height(scroll_h)
                        .min_scrolled_height(scroll_h)
                        .auto_shrink([false, true])
                        .show(ui, run_body)
                        .inner
                } else {
                    run_body(ui)
                }
            });

        // If the musician pressed on the backdrop while an inner popup was
        // open, close that popup immediately so releasing the click won't
        // dismiss the modal underneath.
        if had_popup && modal_resp.backdrop_response.is_pointer_button_down_on() {
            ctx.memory_mut(|m| m.close_popup());
        }

        // 2. Unified Escape, backdrop click-outside, and header × dismissal.
        let mut dismissed = false;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if had_popup {
                ctx.memory_mut(|m| m.close_popup());
            } else if self.dismissible {
                dismissed = true;
            }
        }
        if modal_resp.backdrop_response.clicked() {
            if had_popup || press_had_popup {
                ctx.memory_mut(|m| m.close_popup());
            } else if self.dismissible && !opened_this_frame {
                dismissed = true;
            }
        }
        if close_clicked && self.dismissible {
            dismissed = true;
        }

        if dismissed {
            ctx.memory_mut(|m| m.close_popup());
            ctx.data_mut(|d| d.remove_temp::<Lifecycle>(state_id));
        } else {
            ctx.data_mut(|d| d.insert_temp(state_id, life));
        }

        ModalResponse {
            inner: modal_resp.inner,
            dismissed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> Context {
        let ctx = Context::default();
        install(&ctx);
        ctx
    }

    fn run(ctx: &Context, events: Vec<Event>, draw: impl FnMut(&Context)) {
        let raw = RawInput {
            screen_rect: Some(rect(0., 0., 800., 600.)),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, draw);
    }

    fn click_at(ctx: &Context, at: Pos2, mut draw: impl FnMut(&Context)) {
        run(
            ctx,
            vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut draw,
        );
        run(
            ctx,
            vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            &mut draw,
        );
    }

    #[test]
    fn clicking_outside_dismisses_after_opening_frame_but_inside_and_drags_do_not() {
        let ctx = test_ctx();
        let mut open = true;
        let show = |ctx: &Context, open: &mut bool| {
            if *open {
                let r = Modal::new(Id::new("test-modal"), "Test")
                    .width(240.)
                    .show(ctx, |ui| {
                        ui.label("Body");
                        let _ = ui.add_enabled(false, Button::new("Disabled"));
                    });
                if r.dismissed {
                    *open = false;
                }
            }
        };
        // Opening frame: a pointer release outside on the opening frame must not dismiss it.
        run(
            &ctx,
            vec![Event::PointerButton {
                pos: pos2(20., 20.),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            |ctx| show(ctx, &mut open),
        );
        assert!(open);

        // Clicking inside the centered modal keeps it open.
        click_at(&ctx, pos2(400., 300.), |ctx| show(ctx, &mut open));
        assert!(open);

        // Pressing inside and releasing outside on the backdrop keeps it open.
        run(
            &ctx,
            vec![
                Event::PointerMoved(pos2(400., 300.)),
                Event::PointerButton {
                    pos: pos2(400., 300.),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            |ctx| show(ctx, &mut open),
        );
        run(
            &ctx,
            vec![
                Event::PointerMoved(pos2(20., 20.)),
                Event::PointerButton {
                    pos: pos2(20., 20.),
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            |ctx| show(ctx, &mut open),
        );
        assert!(open);

        // Clicking outside on the backdrop dismisses it cleanly.
        click_at(&ctx, pos2(20., 20.), |ctx| show(ctx, &mut open));
        assert!(!open);
    }

    #[test]
    fn click_outside_and_escape_close_inner_popup_first_then_modal() {
        let ctx = test_ctx();
        let popup_id = Id::new("inner-popup");
        let mut open = true;
        let show = |ctx: &Context, open: &mut bool| {
            if *open {
                let r = Modal::new(Id::new("popup-modal"), "Test")
                    .width(260.)
                    .show(ctx, |ui| {
                        let btn = ui.button("Open");
                        popup_below_widget(
                            ui,
                            popup_id,
                            &btn,
                            PopupCloseBehavior::CloseOnClickOutside,
                            |ui| {
                                ui.label("Popup content");
                            },
                        );
                    });
                if r.dismissed {
                    *open = false;
                }
            }
        };
        // Open modal + inner popup.
        run(&ctx, vec![], |ctx| show(ctx, &mut open));
        ctx.memory_mut(|m| m.open_popup(popup_id));
        run(&ctx, vec![], |ctx| show(ctx, &mut open));
        assert!(ctx.memory(|m| m.is_popup_open(popup_id)));

        // First click outside closes ONLY the popup; modal stays open.
        click_at(&ctx, pos2(20., 20.), |ctx| show(ctx, &mut open));
        assert!(open);
        assert!(!ctx.memory(|m| m.is_popup_open(popup_id)));

        // Reopen popup; first Escape closes ONLY the popup; modal stays open.
        ctx.memory_mut(|m| m.open_popup(popup_id));
        run(&ctx, vec![], |ctx| show(ctx, &mut open));
        run(
            &ctx,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            |ctx| show(ctx, &mut open),
        );
        assert!(open);
        assert!(!ctx.memory(|m| m.is_popup_open(popup_id)));

        // Second Escape dismisses the modal.
        run(
            &ctx,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            |ctx| show(ctx, &mut open),
        );
        assert!(!open);
    }

    #[test]
    fn non_dismissible_modal_ignores_backdrop_click_and_escape() {
        let ctx = test_ctx();
        let mut open = true;
        let show = |ctx: &Context, open: &mut bool| {
            let r = Modal::new(Id::new("locked-modal"), "Busy")
                .width(240.)
                .dismissible(false)
                .show(ctx, |ui| {
                    ui.label("Working");
                });
            if r.dismissed {
                *open = false;
            }
        };
        run(&ctx, vec![], |ctx| show(ctx, &mut open));
        click_at(&ctx, pos2(20., 20.), |ctx| show(ctx, &mut open));
        run(
            &ctx,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            |ctx| show(ctx, &mut open),
        );
        assert!(open);
    }

    #[test]
    fn vscroll_modal_expands_past_default_area_height_when_content_grows() {
        let ctx = test_ctx();
        let mut tall = false;
        let mut button_rect = Rect::NOTHING;
        let mut clicked = false;
        let draw = |ctx: &Context, tall: bool, button_rect: &mut Rect, clicked: &mut bool| {
            let _ = Modal::new(Id::new("vscroll-modal"), "Tall")
                .width(320.)
                .anchor(Align2::CENTER_TOP, vec2(0., 16.))
                .max_height(560.)
                .vscroll(true)
                .show(ctx, |ui| {
                    ui.allocate_space(vec2(10., if tall { 440. } else { 120. }));
                    let btn = ui.button("Bottom action");
                    *button_rect = btn.rect;
                    if btn.clicked() {
                        *clicked = true;
                    }
                });
        };
        // Start short, then grow past egui's 400px default Area height.
        for _ in 0..2 {
            run(&ctx, vec![], |ctx| {
                draw(ctx, tall, &mut button_rect, &mut clicked)
            });
        }
        tall = true;
        for _ in 0..3 {
            run(&ctx, vec![], |ctx| {
                draw(ctx, tall, &mut button_rect, &mut clicked)
            });
        }
        click_at(&ctx, button_rect.center(), |ctx| {
            draw(ctx, tall, &mut button_rect, &mut clicked)
        });
        assert!(clicked, "bottom button {button_rect:?} was clipped");
    }

    #[test]
    fn modal_body_starts_below_header_without_overlap() {
        let ctx = test_ctx();
        let mut body_top = 0.0_f32;
        let id = Id::new("header-gap-modal");
        for _ in 0..2 {
            run(&ctx, vec![], |ctx| {
                let _ = Modal::new(id, "Header title").width(300.).show(ctx, |ui| {
                    body_top = ui.label("First body row").rect.top();
                });
            });
        }
        let card = ctx.memory(|m| m.area_rect(id)).expect("modal area rect");
        // Card top + 16px margin + 22px header + 12px gap = at least 50px below card.top().
        assert!(
            body_top >= card.top() + 48.0,
            "body_top={body_top} overlapped header in card={card:?}"
        );
    }
}
