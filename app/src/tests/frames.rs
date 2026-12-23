use super::*;

impl Desktop {
    fn run_frame(&mut self, mut input: RawInput) -> FullOutput {
        let ctx = self.app.ctx.clone();
        input.screen_rect = Some(rect(0., 0., 1536., 960.));
        input.time = Some(ctx.input(|i| i.time) + f64::from(input.predicted_dt));
        eframe::App::raw_input_hook(&mut self.app, &ctx, &mut input);
        ctx.run(input, |ctx| self.app.draw(ctx))
    }

    pub(super) fn frame_output(&mut self, events: Vec<Input>, close: bool) -> FullOutput {
        let mut input = RawInput {
            events,
            modifiers: self.app.probes.modifiers,
            ..Default::default()
        };
        if close {
            input
                .viewports
                .entry(input.viewport_id)
                .or_default()
                .events
                .push(ViewportEvent::Close);
        }
        self.run_frame(input)
    }

    pub(super) fn files(
        &mut self,
        at: Option<Pos2>,
        paths: &[PathBuf],
        dropped: bool,
    ) -> FullOutput {
        let mut input = RawInput {
            events: vec![at.map_or(Input::PointerGone, Input::PointerMoved)],
            ..Default::default()
        };
        for path in paths {
            if dropped {
                input.dropped_files.push(DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                });
            } else {
                input.hovered_files.push(HoveredFile {
                    path: Some(path.clone()),
                    ..Default::default()
                });
            }
        }
        self.run_frame(input)
    }

    pub(super) fn poll_frame(&mut self) {
        self.run_frame(RawInput {
            predicted_dt: 0.,
            modifiers: self.app.probes.modifiers,
            ..Default::default()
        });
    }

    pub(super) fn wait(&mut self, mut ready: impl FnMut(&Studio) -> bool) {
        let start = Instant::now();
        while !ready(&self.app) {
            self.poll_frame();
            self.check();
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "timeout: {}",
                self.app.status
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn only_scripted_frames_advance_the_clock() {
    let mut d = pages::open();
    let time = |d: &Desktop| d.app.ctx.input(|i| i.time);
    let step = f64::from(RawInput::default().predicted_dt);
    for count in [0, 1, 24] {
        let before = time(&d);
        let mut polls = 0;
        d.wait(|_| {
            polls += 1;
            polls > count
        });
        assert_eq!(time(&d), before);
        d.frame(vec![]);
        assert_eq!(time(&d), before + step);
    }
}
