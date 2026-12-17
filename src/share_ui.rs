use super::*;
use gtk::ResponseType as R;
fn dialog(u: &Ui, title: &str) -> gtk::Dialog {
    let d = gtk::Dialog::builder()
        .transient_for(&u.win)
        .modal(true)
        .title(title)
        .default_width(560)
        .build();
    let body = d.content_area();
    body.set_spacing(12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    d
}
fn paragraph(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(70)
        .build()
}
impl Ui {
    pub(super) fn share(self: &Rc<Self>, manual: bool) {
        let u = self.clone();
        let game = u.game.clone();
        let cat = u.cat.borrow().clone();
        self.busy(if manual {
            "Matching manual DLLs against Thunderstore archives…"
        } else {
            "Preparing your mod list…"
        });
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || sharing::discover(&game, &cat, manual))
                .await
                .unwrap();
            u.finish("Review the mod list before sharing.");
            match result {
                Ok(found) => u.choose(found, manual),
                Err(e) => u.finish(&format!("{e:#}")),
            }
        });
    }
    fn choose(self: &Rc<Self>, found: sharing::Selection, manual: bool) {
        let d = dialog(self, "Share mods");
        let area = d.content_area();
        area.append(&paragraph("Choose mods to share. Required dependencies are added automatically. Only package names and versions are shared. Configs, saves and local files stay on your computer."));
        let list = gtk::Box::new(Vertical, 5);
        let mut choices = vec![];
        for (id, ver) in found.picks {
            let b = gtk::CheckButton::with_label(&format!("{id}   {ver}"));
            b.set_active(true);
            list.append(&b);
            choices.push((b, id, ver));
        }
        if choices.is_empty() {
            list.append(&paragraph("No matched packages yet. Manual matching uses your last BepInEx log and compares local DLLs with downloaded packages."));
        }
        for note in &found.notes {
            list.append(&paragraph(note));
        }
        area.append(
            &gtk::ScrolledWindow::builder()
                .min_content_height(200)
                .max_content_height(360)
                .propagate_natural_height(true)
                .child(&list)
                .build(),
        );
        if !manual && !found.notes.is_empty() {
            d.add_button("Match manual mods", R::Other(1));
        }
        d.add_button("Cancel", R::Cancel);
        d.add_button("Preview code", R::Accept);
        d.set_response_sensitive(R::Accept, !choices.is_empty());
        let u = self.clone();
        d.connect_response(move |d, r| {
            if r == R::Other(1) {
                d.destroy();
                u.share(true);
                return;
            }
            if r != R::Accept {
                d.destroy();
                return;
            }
            let picks = choices
                .iter()
                .filter(|(b, _, _)| b.is_active())
                .map(|(_, id, v)| (id.clone(), v.clone()))
                .collect();
            let result = sharing::archive(
                &u.cat.borrow(),
                sharing::Selection {
                    picks,
                    notes: vec![],
                },
            );
            match result {
                Ok(bytes) => {
                    d.destroy();
                    u.show_code(bytes, None)
                }
                Err(e) => {
                    d.destroy();
                    u.finish(&format!("{e:#}"))
                }
            }
        });
        d.present()
    }
    fn show_code(self: &Rc<Self>, bytes: Vec<u8>, short: Option<String>) {
        let d = dialog(self, "Share code");
        let local = short.is_none();
        let code = short.unwrap_or_else(|| sharing::portable(&bytes));
        let area = d.content_area();
        area.append(&paragraph(if local{"Portable code for this app. Copy it directly, or choose Upload to Thunderstore for a short code. Anyone with the code can see the mod list."}else{"Thunderstore profile code. Send this to your friend."}));
        let field = gtk::Entry::builder().text(&code).editable(false).build();
        area.append(&field);
        if let Ok(p) = sharing::import(&sharing::portable(&bytes), &self.cat.borrow()) {
            let lines = p
                .roots
                .iter()
                .map(|id| format!("{id}   {}", p.catalog[id].versions[0].version_number))
                .collect::<Vec<_>>();
            area.append(&paragraph(&format!(
                "{} packages including dependencies",
                lines.len()
            )));
            area.append(
                &gtk::ScrolledWindow::builder()
                    .min_content_height(130)
                    .max_content_height(300)
                    .propagate_natural_height(true)
                    .child(&paragraph(&lines.join("\n")))
                    .build(),
            );
        }
        d.add_button("Close", R::Cancel);
        if local {
            d.add_button("Upload to Thunderstore", R::Other(1));
        }
        let copy = d
            .add_button("Copy code", R::Accept)
            .downcast::<gtk::Button>()
            .unwrap();
        let u = self.clone();
        d.connect_response(move |d, r| {
            if r == R::Accept {
                d.clipboard().set_text(&code);
                copy.set_label("Copied ✓");
                u.finish("Code copied. Your friend can paste it into Import code.");
                return;
            }
            d.destroy();
            if r == R::Other(1) {
                let u = u.clone();
                let data = bytes.clone();
                let archive = data.clone();
                u.busy("Creating a Thunderstore code…");
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || sharing::upload(&data))
                        .await
                        .unwrap();
                    match result {
                        Ok(id) => {
                            u.finish("Thunderstore code created.");
                            u.show_code(archive, Some(id))
                        }
                        Err(e) => {
                            u.finish(&format!("{e:#}"));
                            u.show_code(archive, None)
                        }
                    }
                });
            }
        });
        d.present();
    }
    pub(super) fn import_code(self: &Rc<Self>) {
        let d = dialog(self, "Import code");
        let field = gtk::Entry::builder()
            .placeholder_text("Thunderstore UUID or REPO1-…")
            .activates_default(true)
            .build();
        d.content_area().append(&paragraph("Paste a friend's code to review the enabled mods. Importing replaces all current mods, including manual installs. A backup is created first. Shared config files are ignored."));
        d.content_area().append(&field);
        d.add_buttons(&[("Cancel", R::Cancel), ("Preview mods", R::Accept)]);
        d.set_default_response(R::Accept);
        let u = self.clone();
        d.connect_response(move |d, r| {
            let code = field.text().to_string();
            d.destroy();
            if r != R::Accept {
                return;
            }
            let u = u.clone();
            u.busy("Refreshing packages and reading the shared profile…");
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || {
                    let fresh = catalog(true)?;
                    sharing::import(&code, &fresh)
                })
                .await
                .unwrap();
                match result {
                    Ok(p) => {
                        u.finish("Review the versions before installing.");
                        u.confirm_with(p.roots, false, Arc::new(p.catalog), Some(p.notes));
                    }
                    Err(e) => u.finish(&format!("Import failed • {e:#}")),
                }
            });
        });
        d.present();
    }
}
