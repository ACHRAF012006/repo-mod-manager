mod design;
use design::*;
mod compat;
mod engine;
mod heal;
mod share_ui;
mod sharing;
use engine::*;
use gtk::{
    Orientation::{Horizontal, Vertical},
    gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::Arc,
};
fn label(s: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(s)
        .xalign(0.)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(60)
        .build()
}
fn btn(s: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(s)
        .valign(gtk::Align::Center)
        .build()
}
fn warning(info: &gtk::Box, text: &str) {
    let l = label(&format!("⚠  {text}"));
    l.set_tooltip_text(Some(text));
    l.add_css_class("warning");
    info.append(&l);
}
fn review_dialog(win: &gtk::ApplicationWindow, msg: String, send: std::sync::mpsc::Sender<bool>) {
    let d = gtk::MessageDialog::builder()
        .transient_for(win)
        .modal(true)
        .text("Potential compatibility issues")
        .secondary_text(
            "The staged mods may call unavailable game code. Patches can affect this check.",
        )
        .build();
    let l = gtk::Label::builder()
        .label(msg)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.)
        .build();
    d.message_area().downcast::<gtk::Box>().unwrap().append(
        &gtk::ScrolledWindow::builder()
            .min_content_width(470)
            .max_content_height(340)
            .propagate_natural_height(true)
            .child(&l)
            .build(),
    );
    d.add_buttons(&[
        ("Cancel", gtk::ResponseType::Cancel),
        ("Install anyway", gtk::ResponseType::Accept),
    ]);
    d.set_default_response(gtk::ResponseType::Cancel);
    d.connect_response(move |d, r| {
        let _ = send.send(r == gtk::ResponseType::Accept);
        d.destroy();
    });
    d.present();
}
struct Ui {
    upgrade: gtk::Button,
    pending: RefCell<Vec<String>>,
    updates: gtk::ToggleButton,
    heading: gtk::Label,
    version: gtk::Label,
    category: gtk::DropDown,
    sort: gtk::DropDown,
    installed_count: gtk::Label,
    update_count: gtk::Label,
    spinner: gtk::Spinner,
    report: RefCell<compat::Report>,
    flagged: RefCell<std::collections::BTreeMap<String, String>>,
    summary: gtk::Button,
    win: gtk::ApplicationWindow,
    body: gtk::Box,
    status: gtk::Label,
    search: gtk::SearchEntry,
    installed: gtk::ToggleButton,
    list: gtk::Box,
    cat: RefCell<Arc<Catalog>>,
    game: PathBuf,
    page: Cell<usize>,
    prev: gtk::Button,
    next: gtk::Button,
    count: gtk::Label,
    scroll: gtk::ScrolledWindow,
    repair: gtk::Button,
}
impl Ui {
    fn busy(&self, s: &str) {
        self.status.set_text(s);
        self.status.set_tooltip_text(Some(s));
        self.spinner.set_visible(true);
        self.spinner.start();
        self.body.set_sensitive(false);
        self.win.set_deletable(false)
    }
    fn finish(&self, s: &str) {
        self.status.set_text(s);
        self.status.set_tooltip_text(Some(s));
        self.spinner.stop();
        self.spinner.set_visible(false);
        self.body.set_sensitive(true);
        self.win.set_deletable(true)
    }
    fn launch(&self) {
        if let Err(e) = Command::new("xdg-open")
            .arg(format!("steam://rungameid/{}", GAME.steam))
            .spawn()
        {
            self.finish(&format!("Steam launch failed • {e}"));
        }
    }
    fn load(self: &Rc<Self>, refresh: bool) {
        self.check(refresh, false)
    }
    fn check(self: &Rc<Self>, refresh: bool, launch_after: bool) {
        self.busy("Checking installed packages and required files…");
        let u = self.clone();
        glib::spawn_future_local(async move {
            let game = u.game.clone();
            let weak: glib::SendWeakRef<gtk::ApplicationWindow> = u.win.downgrade().into();
            let work = gio::spawn_blocking(move || -> anyhow::Result<_> {
                let count = heal::missing(&game)?;
                let mut msg = String::new();
                let cat = match catalog(refresh || count > 0) {
                    Ok(c) => c,
                    Err(e) => {
                        msg = format!(
                            "Catalog refresh failed • {e}. Using cached data. No repairs made."
                        );
                        catalog(false)?
                    }
                };
                if msg.is_empty() {
                    msg = if count > 0 && cat.len() < 100 {
                        "Catalog appears incomplete. Repair paused.".into()
                    } else if count > 0
                        && std::process::Command::new("pgrep")
                            .args(["-ix", "REPO.exe"])
                            .output()?
                            .status
                            .success()
                    {
                        format!(
                            "{count} packages need repair. Close R.E.P.O. and click Check packages."
                        )
                    } else {
                        heal::repair_with(&game, &cat, move |scan| {
                            let weak = weak.clone();
                            let msg = scan.message();
                            let (tx, rx) = std::sync::mpsc::channel();
                            glib::idle_add_once(move || {
                                if let Some(win) = weak.upgrade() {
                                    review_dialog(&win, msg, tx);
                                }
                            });
                            rx.recv().unwrap_or(false)
                        })
                        .unwrap_or_else(|e| format!("Repair paused • {e:#}"))
                    };
                }
                Ok((cat, compat::scan(&game), msg))
            })
            .await
            .unwrap();
            match work {
                Ok((cat, report, msg)) => {
                    u.report.replace(report);
                    u.cat.replace(Arc::new(cat));
                    u.flagged.borrow_mut().clear();
                    u.finish(&msg);
                    u.render();
                    if launch_after && matches!(heal::missing(&u.game), Ok(0)) {
                        u.launch()
                    }
                }
                Err(e) => u.finish(&format!("{e:#}")),
            }
        });
    }
    fn confirm(self: &Rc<Self>, names: Vec<String>, remove: bool) {
        self.confirm_with(names, remove, self.cat.borrow().clone(), None)
    }
    fn confirm_with(
        self: &Rc<Self>,
        names: Vec<String>,
        remove: bool,
        cat: Arc<Catalog>,
        notes: Option<Vec<String>>,
    ) {
        let packages = if remove {
            names.clone()
        } else {
            match plan(&cat, &names) {
                Ok(p) => p,
                Err(e) => {
                    self.status.set_text(&e.to_string());
                    return;
                }
            }
        };
        let replace = notes.is_some();
        let action = if replace {
            "Replace all mods"
        } else if remove {
            "Remove"
        } else {
            "Install / update"
        };
        let db = state(&self.game).unwrap_or_default();
        let details = packages
            .iter()
            .map(|n| {
                if remove {
                    n.clone()
                } else {
                    let needed =
                        (replace && n != LOADER) || needs_install(&self.game, &cat, &db, n);
                    let tag = if !needed {
                        "Keep"
                    } else if names.contains(n) {
                        "Selected"
                    } else {
                        "Auto"
                    };
                    if !needed && n == "BepInEx-BepInExPack" {
                        "Keep   •   Existing BepInEx".into()
                    } else {
                        let version = &cat[n].versions[0].version_number;
                        let from = db
                            .get(n)
                            .filter(|r| r.version != *version)
                            .map(|r| format!("{} → ", r.version))
                            .unwrap_or_default();
                        format!("{tag}   •   {n}   {from}{version}")
                    }
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let details = if let Some(mut notes) = notes {
            let removed = db
                .keys()
                .filter(|name| name.as_str() != LOADER && !packages.contains(name))
                .cloned()
                .collect::<Vec<_>>();
            if !removed.is_empty() {
                notes.push(format!("Moving to backup only • {}", removed.join(", ")));
            }
            let loose = MOD_DIRS
                .iter()
                .filter_map(|dir| dlls(&self.game.join(dir)).ok())
                .flatten()
                .filter(|path| {
                    !db.values().any(|record| {
                        record
                            .files
                            .keys()
                            .any(|file| self.game.join(file) == *path)
                    })
                })
                .count();
            if loose > 0 {
                notes.push(format!("Manual DLLs being moved to backup • {loose}"));
            }
            notes.push(format!(
                "Incoming packages including BepInEx • {}",
                packages.len()
            ));
            format!(
                "Missing packages are fetched automatically. Unavailable mods and their dependents are skipped.\nReplace ALL active plugins and patchers, including manually installed files. Previous folders are backed up in the game directory. Existing settings and saves stay in place. Versions may be downgraded.\n{}\n{details}",
                notes.join("\n")
            )
        } else {
            details
        };
        let msg = format!(
            "{}\n\n{}\n\n{}",
            self.game.display(),
            details,
            if remove {
                "Shared dependencies and configs stay in place."
            } else {
                "Required dependencies install automatically. The existing loader stays in place. Mods run code on your PC."
            }
        );
        let d = gtk::MessageDialog::builder()
            .transient_for(&self.win)
            .modal(true)
            .text(format!("{action} in R.E.P.O.?"))
            .build();
        let l = gtk::Label::builder()
            .label(msg)
            .wrap(true)
            .selectable(true)
            .xalign(0.)
            .build();
        d.message_area().downcast::<gtk::Box>().unwrap().append(
            &gtk::ScrolledWindow::builder()
                .min_content_width(440)
                .max_content_height(360)
                .propagate_natural_height(true)
                .child(&l)
                .build(),
        );
        d.add_buttons(&[
            ("Cancel", gtk::ResponseType::Cancel),
            (action, gtk::ResponseType::Accept),
        ]);
        if replace {
            d.set_default_response(gtk::ResponseType::Cancel);
        }
        let ui = self.clone();
        d.connect_response(move |d, r| {
            d.destroy();
            if r != gtk::ResponseType::Accept {
                return;
            }
            let u = ui.clone();
            let g = u.game.clone();
            let c = cat.clone();
            let n = names.clone();
            u.busy("Checking packages and staging changes…");
            glib::spawn_future_local(async move {
                let weak: glib::SendWeakRef<gtk::ApplicationWindow> = u.win.downgrade().into();
                let (result, report, flags) = gio::spawn_blocking(move || {
                    let mut flags = vec![];
                    let flagged = &mut flags;
                    let review = move |scan: compat::Report| {
                        for (path, reason) in &scan.issues {
                            if let Some(package) = path
                                .strip_prefix("BepInEx/plugins")
                                .ok()
                                .and_then(|p| p.iter().next())
                                .and_then(|x| x.to_str())
                            {
                                flagged.push((package.to_string(), reason.clone()));
                            }
                        }
                        let msg = scan.message();
                        let (tx, rx) = std::sync::mpsc::channel();
                        let weak = weak.clone();
                        glib::idle_add_once(move || {
                            if let Some(win) = weak.upgrade() {
                                review_dialog(&win, msg, tx);
                            }
                        });
                        rx.recv().unwrap_or(false)
                    };
                    let result = if remove {
                        apply_review(&g, &c, &n, true, review)
                    } else {
                        heal::install(&g, &c, &n, replace, review)
                    };
                    let report = result.is_ok().then(|| compat::scan(&g));
                    (result, report, flags)
                })
                .await
                .unwrap();
                u.flagged.borrow_mut().extend(flags);
                if let Some(report) = report {
                    u.report.replace(report);
                }
                u.finish(&result.unwrap_or_else(|e| format!("{e:#}")));
                u.render();
            });
        });
        d.present();
    }
    fn render(self: &Rc<Self>) {
        while let Some(w) = self.list.first_child() {
            self.list.remove(&w)
        }
        let c = self.cat.borrow();
        let db = match state(&self.game) {
            Ok(db) => db,
            Err(e) => {
                self.status.set_text(&e.to_string());
                return;
            }
        };
        let report = self.report.borrow();
        let gamever = if report.version.is_empty() {
            "version unknown"
        } else {
            &report.version
        };
        self.version
            .set_text(&format!("R.E.P.O.  {gamever}   •   Steam"));
        let summary = if !report.scanned {
            "Scan unavailable".into()
        } else if report.issues.is_empty() {
            "✓   No compatibility warnings".into()
        } else {
            format!("⚠   {} compatibility warnings", report.issues.len())
        };
        if report.scanned && report.issues.is_empty() {
            self.summary.remove_css_class("warning")
        } else {
            self.summary.add_css_class("warning")
        }
        self.summary.set_label(&summary);
        let q = self.search.text().trim().to_lowercase();
        let compact = |s: &str| s.replace([' ', '_', '-'], "");
        let query = compact(&q);
        let mine = self.installed.is_active();
        let updates = self.updates.is_active();
        let available = |n: &String| {
            db.get(n).is_some_and(|r| {
                c.get(n).is_some_and(|p| {
                    !p.is_deprecated
                        && p.versions[0].is_active
                        && p.versions[0].version_number != r.version
                        && n != LOADER
                })
            })
        };
        let ids: Vec<_> = db.keys().filter(|n| available(n)).cloned().collect();
        let pending = ids.len();
        self.pending.replace(ids);
        self.upgrade.set_visible(updates && pending > 0);
        self.installed_count.set_text(&db.len().to_string());
        self.installed_count
            .set_tooltip_text(Some("Managed packages"));
        self.installed_count.set_visible(true);
        self.update_count.set_text(&pending.to_string());
        self.update_count.set_visible(true);
        self.heading.set_text(if updates {
            "Updates"
        } else if mine {
            "Installed"
        } else {
            "Discover"
        });
        let category = self.category.selected() as usize;
        let mut rows = vec![];
        for (n, p) in c.iter() {
            if matches!(n.as_str(), "ebkr-r2modman" | "Kesomannen-GaleModManager") {
                continue;
            }
            if updates && !available(n) {
                continue;
            }
            if category > 0
                && !p
                    .categories
                    .iter()
                    .any(|cat| Some(&cat.as_str()) == CATEGORIES.get(category))
            {
                continue;
            }
            if mine && !db.contains_key(n) {
                continue;
            }
            if !mine
                && !updates
                && (p
                    .categories
                    .iter()
                    .any(|s| matches!(s.as_str(), "Modpacks" | "Mod Managers" | "NSFW")))
            {
                continue;
            }
            let v = &p.versions[0];
            let key = n.to_lowercase();
            if !compact(&key).contains(&query) && !v.description.to_lowercase().contains(&q) {
                continue;
            }
            rows.push((
                if mine
                    && db
                        .get(n)
                        .is_some_and(|rec| rec.files.keys().any(|p| report.issues.contains_key(p)))
                {
                    -1
                } else if p.is_deprecated || !v.is_active {
                    4
                } else if key
                    .split_once('-')
                    .is_some_and(|(_, x)| compact(x).starts_with(&query))
                {
                    0
                } else if compact(&key).contains(&query) {
                    1
                } else {
                    2
                },
                match self.sort.selected() {
                    1 => 0,
                    2 => v.file_size as i64,
                    3 => -(v.file_size as i64),
                    _ => -p.rating_score,
                },
                n.clone(),
                false,
            ));
        }
        let logs =
            std::fs::read_to_string(self.game.join("BepInEx/LogOutput.log")).unwrap_or_default();
        let failures = logs
            .lines()
            .filter(|l| {
                l.contains("missing dependencies:")
                    && (l.contains("REPOLib") && !db.contains_key("Zehs-REPOLib")
                        || l.contains("nickklmao.repoconfig")
                            && !db.contains_key("REPOModding-REPOConfig"))
            })
            .count();
        self.repair.set_visible(failures > 0);
        if mine && category == 0 {
            let managed = db
                .iter()
                .filter(|(n, _)| c.contains_key(*n))
                .map(|(_, r)| r)
                .flat_map(|r| r.files.keys())
                .map(|p| self.game.join(p))
                .collect::<std::collections::HashSet<_>>();
            if let Ok(files) = dlls(&self.game.join("BepInEx/plugins")) {
                for p in files {
                    let file = p
                        .strip_prefix(self.game.join("BepInEx/plugins"))
                        .unwrap()
                        .display()
                        .to_string();
                    if !managed.contains(&p) && file.to_lowercase().contains(&q) {
                        rows.push((
                            if report
                                .issues
                                .contains_key(p.strip_prefix(&self.game).unwrap())
                            {
                                -1
                            } else {
                                3
                            },
                            0,
                            file,
                            true,
                        ));
                    }
                }
            }
        }
        if self.sort.selected() == 1 {
            rows.sort_by_cached_key(|(rank, _, n, _)| {
                (
                    *rank,
                    n.split_once('-').map_or(n.as_str(), |v| v.1).to_lowercase(),
                )
            })
        } else {
            rows.sort();
        }
        let mut jobs = vec![];
        let page = self.page.get().min(rows.len().saturating_sub(1) / 25);
        self.page.set(page);
        self.prev.set_sensitive(page > 0);
        self.next.set_sensitive(rows.len() > (page + 1) * 25);
        self.count.set_text(&format!(
            "{} results    ·    Page {} of {}",
            rows.len(),
            page + 1,
            rows.len().div_ceil(25).max(1)
        ));
        if rows.is_empty() {
            let empty = caption(
                if updates && pending == 0 {
                    "All managed mods are up to date"
                } else {
                    "No matches. Try another search or category."
                },
                "byline",
            );
            empty.set_halign(gtk::Align::Center);
            empty.set_margin_top(60);
            self.list.append(&empty)
        }
        for (_, _, n, manual) in rows.into_iter().skip(page * 25).take(25) {
            let row = gtk::Box::new(Horizontal, 12);
            row.add_css_class("card");
            let thumb = thumbnail();
            row.append(&thumb);
            let info = gtk::Box::new(Vertical, 4);
            info.set_valign(gtk::Align::Center);
            info.set_hexpand(true);
            row.append(&info);
            if manual {
                info.append(&label(&n));
                info.append(&label("Manual installation • Read only"));
                if let Some(msg) = report
                    .issues
                    .get(&PathBuf::from("BepInEx/plugins").join(&n))
                {
                    warning(&info, msg)
                }
            } else {
                let p = &c[&n];
                let v = &p.versions[0];
                let (author, name) = n.split_once('-').unwrap_or(("", &n));
                jobs.push((format!("{n}-{}", v.version_number), thumb.downgrade()));
                let title = label(&name.replace('_', " "));
                title.set_tooltip_text(Some(&n));
                title.add_css_class("heading");
                let title_row = gtk::Box::new(Horizontal, 9);
                title.set_hexpand(false);
                title_row.append(&title);
                let byline = label(&format!("by {author}"));
                byline.add_css_class("byline");
                title_row.append(&byline);
                info.append(&title_row);
                let desc = label(&v.description.replace('\n', " "));
                desc.add_css_class("description");
                desc.set_tooltip_text(Some(&v.description));
                info.append(&desc);
                let ver = if let Some(rec) = db.get(&n).filter(|r| r.version != v.version_number) {
                    format!("v{} → v{}", rec.version, v.version_number)
                } else {
                    format!("v{}", v.version_number)
                };
                let mut tags = vec![ver, size(v.file_size)];
                if let Some(cat) = p.categories.iter().find(|s| {
                    !matches!(
                        s.as_str(),
                        "Mods" | "Misc" | "AI Generated" | "Client-side" | "Server-side"
                    )
                }) {
                    tags.push(cat.clone());
                }
                if !v.dependencies.is_empty() {
                    tags.push(format!(
                        "{} {}",
                        v.dependencies.len(),
                        if v.dependencies.len() == 1 {
                            "dependency"
                        } else {
                            "dependencies"
                        }
                    ));
                }
                let meta = label(&tags.join("     ·     "));
                meta.add_css_class("meta");
                info.append(&meta);
                let link = gtk::LinkButton::new(&format!(
                    "https://thunderstore.io/c/{}/p/{author}/{name}/",
                    GAME.slug
                ));
                link.set_child(Some(&glyph("external-link-symbolic")));
                link.set_tooltip_text(Some("View on Thunderstore"));
                link.set_valign(gtk::Align::Center);
                row.append(&link);
                if let Some(rec) = db.get(&n) {
                    for path in rec.files.keys() {
                        if let Some(msg) = report.issues.get(path) {
                            warning(&info, msg)
                        }
                    }
                }
                if !db.contains_key(&n)
                    && let Some(reason) = self.flagged.borrow().get(&n)
                {
                    warning(&info, reason)
                }
                let planned = plan(&c, std::slice::from_ref(&n));
                if let Err(e) = &planned {
                    warning(&info, &format!("Unavailable • {e}"))
                }
                let loaded = n == "BepInEx-BepInExPack" && loader(&self.game);
                let current = loaded || db.get(&n).is_some_and(|r| r.version == v.version_number);
                let repair = current
                    && !loaded
                    && planned.as_ref().is_ok_and(|deps| {
                        deps.iter()
                            .any(|dep| needs_install(&self.game, &c, &db, dep))
                    });
                let b = btn(if planned.is_err() {
                    "Unavailable"
                } else if repair {
                    "Repair / update"
                } else if current {
                    "Installed"
                } else if db.contains_key(&n) {
                    "Update"
                } else {
                    "Install"
                });
                b.set_sensitive(planned.is_ok() && (!current || repair));
                if b.is_sensitive() {
                    b.add_css_class("install")
                }
                if current && !repair && planned.is_ok() {
                    b.add_css_class("done");
                    b.set_label("✓  Installed");
                }
                let u = Rc::downgrade(self);
                let id = n.clone();
                b.connect_clicked(move |_| u.upgrade().unwrap().confirm(vec![id.clone()], false));
                row.append(&b);
                if (mine || updates) && db.contains_key(&n) && !loaded {
                    let b = btn("");
                    b.set_icon_name("user-trash-symbolic");
                    b.add_css_class("icon");
                    b.add_css_class("delete");
                    b.set_tooltip_text(Some("Remove mod"));
                    let u = Rc::downgrade(self);
                    b.connect_clicked(move |_| u.upgrade().unwrap().confirm(vec![n.clone()], true));
                    row.append(&b);
                }
            }
            self.list.append(&row)
        }
        artwork(jobs);
        self.scroll.vadjustment().set_value(0.);
    }
}
fn main() {
    let app = gtk::Application::builder()
        .application_id("io.local.RepoManager")
        .build();
    app.connect_activate(build_ui);
    app.run();
}
fn build_ui(a: &gtk::Application) {
    if let Some(w) = a.active_window() {
        w.present();
        return;
    }
    let win = gtk::ApplicationWindow::builder()
        .application(a)
        .title("R.E.P.O. Mod Manager")
        .default_width(1130)
        .default_height(790)
        .build();
    let css = gtk::CssProvider::new();
    css.load_from_data(include_str!("style.css"));
    win.set_icon_name(Some("io.local.RepoManager"));
    gtk::style_context_add_provider_for_display(&WidgetExt::display(&win), &css, 800);
    let game = match detect() {
        Ok(g) => g,
        Err(e) => {
            win.set_child(Some(&gtk::Label::new(Some(&e.to_string()))));
            win.present();
            return;
        }
    };
    let body = gtk::Box::new(Horizontal, 0);
    let side = gtk::Box::new(Vertical, 5);
    side.add_css_class("sidebar");
    side.set_width_request(191);
    side.set_hexpand(false);
    body.append(&side);
    let brand = gtk::Box::new(Horizontal, 11);
    brand.add_css_class("brand");
    let logo = logo();
    logo.set_pixel_size(42);
    brand.append(&logo);
    let text = gtk::Box::new(Vertical, 1);
    text.append(&caption("R.E.P.O.", "wordmark"));
    text.append(&caption("MOD MANAGER", "micro"));
    brand.append(&text);
    side.append(&brand);
    let section = |s| {
        let l = caption(s, "micro");
        l.add_css_class("section");
        side.append(&l);
    };
    section("LIBRARY");
    let (browse, _) = nav("Discover", "view-grid-symbolic");
    let (installed, installed_count) = nav("Installed", "folder-download-symbolic");
    let (updates, update_count) = nav("Updates", "software-update-available-symbolic");
    browse.set_widget_name("browse");
    installed.set_widget_name("installed");
    updates.set_widget_name("updates");
    installed.set_group(Some(&browse));
    updates.set_group(Some(&browse));
    browse.set_active(true);
    for b in [&browse, &installed, &updates] {
        side.append(b)
    }
    side.append(&gtk::Separator::new(Horizontal));
    section("TOOLS");
    let check = action("Check packages", "emblem-ok-symbolic");
    let open = action("Game folder", "folder-open-symbolic");
    let refresh = action("Refresh catalog", "view-refresh-symbolic");
    check.set_tooltip_text(Some("Restore missing files and dependencies. Back up and remove managed mods that require unavailable packages."));
    open.set_tooltip_text(Some(&game.display().to_string()));
    let dir = game.clone();
    open.connect_clicked(move |_| {
        let _ = Command::new("xdg-open").arg(&dir).spawn();
    });
    for b in [&check, &refresh, &open] {
        b.add_css_class("utility");
        b.child().unwrap().set_halign(gtk::Align::Start);
        side.append(b)
    }
    let space = gtk::Box::new(Vertical, 0);
    space.set_vexpand(true);
    side.append(&space);
    let version = caption("Detecting game…", "meta");
    version.set_halign(gtk::Align::Center);
    version.set_margin_bottom(8);
    side.append(&version);
    let play = action("Play on Steam", "media-playback-start-symbolic");
    play.add_css_class("play");
    side.append(&play);
    let main = gtk::Box::new(Vertical, 13);
    main.add_css_class("content");
    main.set_hexpand(true);
    body.append(&main);
    let top = gtk::Box::new(Horizontal, 10);
    let heading = label("Discover");
    heading.set_widget_name("heading");
    heading.add_css_class("page-title");
    top.append(&heading);
    let share = action("Share mods", "send-to-symbolic");
    let import = action("Import code", "document-open-symbolic");
    share.set_widget_name("share");
    import.set_widget_name("import");
    top.append(&import);
    top.append(&share);
    main.append(&top);
    let bar = gtk::Box::new(Horizontal, 9);
    bar.add_css_class("bar");
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search mods or authors")
        .hexpand(true)
        .build();
    search.set_widget_name("search");
    let category = gtk::DropDown::from_strings(CATEGORIES);
    category.set_widget_name("category");
    let sort =
        gtk::DropDown::from_strings(&["Top rated", "Name A–Z", "Smallest first", "Largest first"]);
    sort.set_widget_name("sort");
    sort.set_tooltip_text(Some("Sort mods"));
    category.set_tooltip_text(Some("Filter by category"));
    bar.append(&search);
    bar.append(&category);
    bar.append(&sort);
    main.append(&bar);
    let repair = btn("Missing libraries detected   •   Review REPOLib, REPOConfig and MenuLib");
    repair.set_widget_name("repair");
    repair.set_visible(false);
    main.append(&repair);
    let sub = gtk::Box::new(Horizontal, 10);
    let count = label("");
    count.set_widget_name("count");
    count.add_css_class("meta");
    sub.append(&count);
    let upgrade = btn("Update all");
    upgrade.add_css_class("install");
    upgrade.set_visible(false);
    sub.append(&upgrade);
    let summary = btn("Checking compatibility…");
    summary.add_css_class("footer-health");
    summary.set_tooltip_text(Some("Show installed mods and warnings"));
    sub.append(&summary);
    main.append(&sub);
    let list = gtk::Box::new(Vertical, 9);
    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .build();
    main.append(&scroll);
    let foot = gtk::Box::new(Horizontal, 9);
    foot.add_css_class("footer");
    let spinner = gtk::Spinner::new();
    foot.append(&spinner);
    let status = label("");
    status.add_css_class("status");
    status.set_selectable(true);
    foot.append(&status);
    let prev = btn("Previous");
    let next = btn("Next");
    foot.append(&prev);
    foot.append(&next);
    main.append(&foot);
    win.set_child(Some(&body));
    let keys = gtk::EventControllerKey::new();
    let field = search.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) && key == gtk::gdk::Key::f {
            field.grab_focus();
            field.select_region(0, -1);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    let u = Rc::new(Ui {
        upgrade,
        pending: Default::default(),
        updates,
        heading,
        version,
        category,
        sort,
        installed_count,
        update_count,
        spinner,
        report: Default::default(),
        flagged: Default::default(),
        summary,
        win,
        body,
        status,
        search,
        installed,
        list,
        cat: Default::default(),
        game,
        page: Cell::new(0),
        prev,
        next,
        count,
        scroll,
        repair,
    });
    let x = u.clone();
    u.upgrade
        .connect_clicked(move |_| x.confirm(x.pending.borrow().clone(), false));
    let x = u.clone();
    u.search.connect_search_changed(move |_| {
        x.page.set(0);
        x.render()
    });
    for tab in [&browse, &u.installed, &u.updates] {
        let x = u.clone();
        tab.connect_toggled(move |t| {
            if t.is_active() {
                x.page.set(0);
                x.category.set_selected(0);
                x.search.set_text("");
                x.render();
            }
        });
    }
    for filter in [&u.category, &u.sort] {
        let x = u.clone();
        filter.connect_selected_notify(move |_| {
            x.page.set(0);
            x.render()
        });
    }
    let x = u.clone();
    refresh.connect_clicked(move |_| x.load(true));
    let x = u.clone();
    play.connect_clicked(move |_| match heal::missing(&x.game) {
        Ok(0) => x.launch(),
        Ok(_) => x.check(true, true),
        Err(e) => x.finish(&format!("Unable to check packages • {e:#}")),
    });
    let x = u.clone();
    check.connect_clicked(move |_| x.load(false));
    let x = u.clone();
    u.next.connect_clicked(move |_| {
        x.page.set(x.page.get() + 1);
        x.render()
    });
    let x = u.clone();
    u.prev.connect_clicked(move |_| {
        x.page.set(x.page.get().saturating_sub(1));
        x.render()
    });
    let x = u.clone();
    u.repair.connect_clicked(move |_| {
        x.confirm(
            vec!["Zehs-REPOLib".into(), "REPOModding-REPOConfig".into()],
            false,
        )
    });
    let x = u.clone();
    u.summary.connect_clicked(move |_| {
        x.search.set_text("");
        x.category.set_selected(0);
        x.installed.set_active(true);
        x.page.set(0);
        x.render();
    });
    let x = u.clone();
    share.connect_clicked(move |_| x.share(false));
    let x = u.clone();
    import.connect_clicked(move |_| x.import_code());
    u.win.present();
    u.load(false);
}
#[test]
#[ignore]
fn interface() {
    gtk::init().unwrap();
    let app = gtk::Application::builder()
        .application_id("io.local.RepoManagerTest")
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    build_ui(&app);
    let w = app.active_window().unwrap();
    let body = w.child().unwrap().downcast::<gtk::Box>().unwrap();
    let ctx = glib::MainContext::default();
    while !body.is_sensitive() {
        ctx.iteration(true);
    }
    fn find(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
        if root.widget_name() == name {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(w) = child {
            if let Some(b) = find(&w, name) {
                return Some(b);
            }
            child = w.next_sibling();
        }
        None
    }
    let button = |id: &str| {
        find(body.upcast_ref(), id)
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
    };
    let widget = |name: &str| find(body.upcast_ref(), name).unwrap();
    let heading = widget("heading").downcast::<gtk::Label>().unwrap();
    let count = widget("count").downcast::<gtk::Label>().unwrap();
    let category = widget("category").downcast::<gtk::DropDown>().unwrap();
    let sort = widget("sort").downcast::<gtk::DropDown>().unwrap();
    let search = widget("search").downcast::<gtk::SearchEntry>().unwrap();
    for (id, title) in [
        ("installed", "Installed"),
        ("updates", "Updates"),
        ("browse", "Discover"),
    ] {
        widget(id)
            .downcast::<gtk::ToggleButton>()
            .unwrap()
            .set_active(true);
        assert_eq!(heading.text(), title);
    }
    let all = count.text();
    category.set_selected(5);
    assert_ne!(count.text(), all);
    sort.set_selected(1);
    category.set_selected(0);
    search.set_text("impossible_query_xyz_no_packages");
    search.emit_by_name::<()>("search-changed", &[]);
    assert!(count.text().starts_with("0 results"));
    search.set_text("repo lib");
    search.emit_by_name::<()>("search-changed", &[]);
    assert!(!count.text().starts_with("0 results"));
    search.set_text("");
    let repair = button("repair");
    repair.emit_clicked();
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .find_map(|x| x.downcast::<gtk::MessageDialog>().ok())
        .unwrap();
    dialog.response(gtk::ResponseType::Cancel);
    assert!(body.is_sensitive());
    for response in [gtk::ResponseType::Cancel, gtk::ResponseType::Accept] {
        let (tx, rx) = std::sync::mpsc::channel();
        review_dialog(&w.clone().downcast().unwrap(), "Test warning".into(), tx);
        let dialog = gtk::Window::list_toplevels()
            .into_iter()
            .find_map(|x| x.downcast::<gtk::MessageDialog>().ok())
            .unwrap();
        dialog.response(response);
        assert_eq!(
            rx.try_recv().unwrap(),
            response == gtk::ResponseType::Accept
        );
    }
    let share = button("share");
    let import = button("import");
    let find_dialog = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .find_map(|x| x.downcast::<gtk::Dialog>().ok())
            .unwrap()
    };
    share.emit_clicked();
    while !body.is_sensitive() {
        ctx.iteration(true);
    }
    let choose = find_dialog();
    assert_eq!(choose.title().unwrap(), "Share mods");
    choose.response(gtk::ResponseType::Cancel);
    import.emit_clicked();
    let prompt = find_dialog();
    let field = prompt
        .content_area()
        .last_child()
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    let c = catalog(false).unwrap();
    let code = sharing::portable(
        &sharing::archive(
            &c,
            sharing::Selection {
                picks: [(
                    "Zehs-REPOLib".to_owned(),
                    c["Zehs-REPOLib"].versions[0].version_number.clone(),
                )]
                .into(),
                notes: vec![],
            },
        )
        .unwrap(),
    );
    field.set_text(&code);
    prompt.response(gtk::ResponseType::Accept);
    while !body.is_sensitive() {
        ctx.iteration(true);
    }
    let preview = find_dialog();
    assert!(preview.is::<gtk::MessageDialog>());
    preview.response(gtk::ResponseType::Cancel);
    w.destroy();
}
