use super::*;
pub fn caption(text: &str, style: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.).build();
    l.add_css_class(style);
    l
}
pub fn glyph(icon: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(icon);
    i.set_pixel_size(17);
    i
}
pub fn action(text: &str, icon: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .valign(gtk::Align::Center)
        .tooltip_text(text)
        .build();
    let line = gtk::Box::new(Horizontal, 9);
    line.set_halign(gtk::Align::Center);
    line.append(&glyph(icon));
    line.append(&caption(text, "action-label"));
    b.set_child(Some(&line));
    b
}
pub fn nav(text: &str, icon: &str) -> (gtk::ToggleButton, gtk::Label) {
    let button = gtk::ToggleButton::new();
    button.add_css_class("nav");
    let line = gtk::Box::new(Horizontal, 12);
    line.append(&glyph(icon));
    let title = caption(text, "nav-title");
    title.set_hexpand(true);
    line.append(&title);
    let count = caption("", "badge");
    count.set_visible(false);
    line.append(&count);
    button.set_child(Some(&line));
    (button, count)
}
pub fn logo() -> gtk::Image {
    let stream =
        gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(include_bytes!("logo.svg")));
    let pix = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(
        &stream,
        42,
        42,
        true,
        None::<&gio::Cancellable>,
    );
    pix.map(|p| gtk::Image::from_pixbuf(Some(&p)))
        .unwrap_or_else(|_| glyph("package-x-generic-symbolic"))
}
pub const CATEGORIES: &[&str] = &[
    "All categories",
    "Audio",
    "Client-side",
    "Cosmetics",
    "Drones",
    "Items",
    "Levels",
    "Libraries",
    "Misc",
    "Monsters",
    "Quality Of Life",
    "Server-side",
    "Tools",
    "Upgrades",
    "Valuables",
    "Weapons",
];
pub fn size(n: u64) -> String {
    if n < 1_000_000 {
        format!("{} KB", n.div_ceil(1000))
    } else {
        format!("{:.1} MB", n as f64 / 1e6)
    }
}

fn fetch_icon(key: &str) -> Option<PathBuf> {
    if !key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        return None;
    }
    let dir = home().join(".cache/repo-manager/icons");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{key}.png"));
    if !path.exists() {
        let temp = tempfile::NamedTempFile::new_in(&dir).ok()?;
        let status = Command::new("curl")
            .args([
                "-q",
                "--proto",
                "=https",
                "--max-filesize",
                "2097152",
                "--max-time",
                "8",
                "-fsL",
                "-o",
            ])
            .arg(temp.path())
            .arg(format!(
                "https://ccdn.thunderstore.io/live/repository/icons/{key}.png"
            ))
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        let bytes = std::fs::read(temp.path()).ok()?;
        if bytes.len() < 24
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || [16, 20]
                .iter()
                .any(|&i| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) > 2048)
        {
            return None;
        }
        temp.persist(&path).ok()?;
    }
    Some(path)
}
pub fn thumbnail() -> gtk::Image {
    let image = glyph("application-x-addon-symbolic");
    image.set_pixel_size(30);
    image.set_size_request(64, 64);
    image.set_valign(gtk::Align::Center);
    image.add_css_class("thumb");
    image.set_overflow(gtk::Overflow::Hidden);
    image
}
pub fn artwork(jobs: Vec<(String, glib::WeakRef<gtk::Image>)>) {
    let queue = Rc::new(RefCell::new(std::collections::VecDeque::from(jobs)));
    for _ in 0..4 {
        let q = queue.clone();
        glib::spawn_future_local(async move {
            loop {
                let Some((k, weak)) = q.borrow_mut().pop_front() else {
                    break;
                };
                if weak.upgrade().is_none() {
                    continue;
                }
                if let Ok(Some(path)) = gio::spawn_blocking(move || fetch_icon(&k)).await
                    && let Some(widget) = weak.upgrade()
                    && let Ok(p) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 64, 64, true)
                {
                    widget.set_pixel_size(64);
                    widget.set_from_pixbuf(Some(&p));
                }
            }
        });
    }
}
