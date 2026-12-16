use super::*;

pub(super) struct Comparison {
    report: Value,
    selected: Vec<bool>,
    resolve: bool,
}
impl Editor {
    pub(crate) fn compare(&mut self, report: Value) {
        let count = report["choices"].as_array().map_or(0, Vec::len);
        self.comp = Some(Comparison {
            report,
            selected: vec![false; count],
            resolve: false,
        });
    }
}

impl Studio {
    pub(super) fn take_picker(&mut self, ui: &mut Ui, s: &Song) {
        ui.menu_button("Takes",|ui|{
            ui.strong(&s.title);
            if ui.button("New take…").clicked(){ui.close_menu();self.new_take(s);}
            for link in s.links.as_array().into_iter().flatten(){
                let Some(name)=link["name"].as_str() else{continue};
                ui.horizontal(|ui|{
                    let label=if link["child"]==true{"Listen / edit"}else{"Return to parent"};
                    if ui.button(format!("{label} · {name}")).clicked(){
                        ui.close_menu();
                        if self.playing{self.stop();}
                        self.send(json!({"op":"open","take":true,"path":s.workspace.with_file_name(name),"identity":link["identity"]}));
                    }
                    if link["child"]==true && ui.button("Compare").clicked(){
                        ui.close_menu();
                        self.send(json!({"op":"compare_take","name":name,"identity":link["identity"]}));
                    }
                });
            }
        });
    }
    pub(super) fn take_comparison(&mut self, ui: &mut Ui, s: &Song) {
        let Some(c) = &mut self.pages.comp else {
            return;
        };
        let r = &c.report;
        let mut accept = None;
        let mut open = true;
        Window::new("Compare takes").open(&mut open).default_width(530.).show(ui.ctx(),|ui|{
            ui.label(format!("{} → {}",r["name"].as_str().unwrap_or_default(),s.title));
            if s.token!=r["token"] || self.pages.saves.active(){
                ui.label("Song changed. Compare again before adopting.");
                return;
            }
            let mut conflict=false;
            ScrollArea::both().max_height(320.).show(ui,|ui|{
                for (i,row) in r["choices"].as_array().into_iter().flatten().enumerate(){
                    let e=&row["edit"];
                    let path=e["path"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" / ");
                    if ui.checkbox(&mut c.selected[i],path).changed(){
                        for required in row["requires"].as_array().into_iter().flatten(){
                            c.selected[required.as_u64().unwrap() as usize]=c.selected[i];
                        }
                    }
                    for edit in row["also"].as_array().into_iter().flatten(){
                        ui.label(format!("Also changes {}",edit["path"]));
                    }
                    if let Some(reason)=row["blocked"].as_str(){ui.colored_label(ACCENT,reason);}
                    for path in row["conflicts"].as_array().into_iter().flatten(){ui.colored_label(ACCENT,format!("Conflicting edit {path}"));}
                    if row["conflict"]==true{
                        ui.colored_label(ACCENT,"Both edited this setting");
                        conflict|=c.selected[i];
                    }
                    ui.monospace(format!("{} → {}",row["current"],e["value"]));
                }
            });
            if c.selected.is_empty(){ui.label("No remaining changes.");}
            if conflict{ui.checkbox(&mut c.resolve,"Use the take for selected conflicts");}
            let indices=c.selected.iter().enumerate().filter_map(|(i,b)|b.then_some(i)).collect::<Vec<_>>();
            if ui.add_enabled(!indices.is_empty() && (!conflict || c.resolve),Button::new("Keep selected changes")).clicked(){
                accept=Some(json!({"op":"adopt_take","name":r["name"],"identity":r["identity"],"source":r["source"],"choices":indices,"resolve":if conflict{"take"}else{""}}));
            }
        });
        if !open || accept.is_some() {
            self.pages.comp = None;
        }
        if let Some(cmd) = accept {
            self.page_write(cmd);
        }
    }
}
