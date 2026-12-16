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
            let links=s.links.as_array().into_iter().flatten();
            if !links.clone().any(|l|l["role"]=="main") && ui.button("Protect main + start paired takes").on_hover_text("Keep this version for comparison. Open your take and reserve a second one for the agent.").clicked(){
                ui.close_menu();
                if self.playing{self.stop();}
                self.send(json!({"op":"fork","paired":true}));
            }
            for link in s.links.as_array().into_iter().flatten(){
                let Some(name)=link["name"].as_str() else{continue};
                ui.horizontal(|ui|{
                    let label=if link["role"]=="main"{"Review main"}else if link["child"]==true{"Listen / edit"}else{"Return to parent"};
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
            for hint in r["listen_for"].as_array().into_iter().flatten().take(4){
                ui.colored_label(ACCENT,hint.as_str().unwrap_or_default());
            }
            let mut conflict=false;
            ScrollArea::both().max_height(320.).show(ui,|ui|{
                for (i,row) in r["choices"].as_array().into_iter().flatten().enumerate(){
                    let e=&row["edit"];
                    let path=e["path"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" / ");
                    if ui.checkbox(&mut c.selected[i], format!("{}  {path}",i+1)).changed() && row["scope_warning"].is_null(){
                        for required in row["requires"].as_array().into_iter().flatten(){
                            c.selected[required.as_u64().unwrap() as usize]=c.selected[i];
                        }
                    }
                    if let Some(hint)=row["scope_warning"].as_str() {
                        let indices=row["requires"].as_array().unwrap().iter().map(|v|(v.as_u64().unwrap()+1).to_string()).collect::<Vec<_>>().join(", ");
                        ui.colored_label(ACCENT,format!("Requires {indices}. {hint}"));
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
            let ready=!indices.is_empty() && (!conflict || c.resolve) && indices.iter().all(|&i|{
                let row=&r["choices"][i];
                row["blocked"].is_null() && row["requires"].as_array().into_iter().flatten().all(|n|c.selected[n.as_u64().unwrap() as usize])
            });
            if ui.add_enabled(ready,Button::new("Try together in a new take")).on_hover_text("Open an editable comp. Press Space to listen, then return to compare.").clicked(){
                accept=Some(json!({"op":"fork","comp":true,"name":r["name"],"identity":r["identity"],"source":r["source"],"choices":indices,"resolve":if conflict{"take"}else{""}}));
            }
            if ui.add_enabled(ready,Button::new("Keep selected changes")).clicked(){
                accept=Some(json!({"op":"adopt_take","name":r["name"],"identity":r["identity"],"source":r["source"],"choices":indices,"resolve":if conflict{"take"}else{""}}));
            }
        });
        if !open || accept.is_some() {
            self.pages.comp = None;
        }
        if let Some(cmd) = accept {
            if cmd["op"] == "fork" {
                if self.playing {
                    self.stop();
                }
                self.send(cmd);
            } else {
                self.page_write(cmd);
            }
        }
    }
}
