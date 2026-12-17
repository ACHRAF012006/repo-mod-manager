use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf as P},
    process::Command,
};
pub struct Game {
    pub steam: &'static str,
    pub slug: &'static str,
    exe: &'static str,
}
pub const GAME: Game = Game {
    steam: "3241660",
    slug: "repo",
    exe: "REPO.exe",
};
pub fn home() -> P {
    P::from(env::var_os("HOME").unwrap())
}
pub fn detect() -> Result<P> {
    let mut dirs = vec![];
    if let Some(d) = env::var_os("REPO_DIR") {
        dirs.push(P::from(d))
    } else {
        for root in [
            ".local/share/Steam",
            ".steam/steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
            "snap/steam/common/.local/share/Steam",
        ] {
            let steam = home().join(root);
            let libs =
                fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
            for lib in std::iter::once(steam)
                .chain(libs.lines().filter_map(|l| field(l, "path").map(P::from)))
            {
                let apps = lib.join("steamapps");
                if let Ok(m) =
                    fs::read_to_string(apps.join(format!("appmanifest_{}.acf", GAME.steam)))
                    && let Some(name) = m.lines().find_map(|l| field(l, "installdir"))
                {
                    dirs.push(apps.join("common").join(name))
                }
            }
        }
    }
    Ok(dirs
        .into_iter()
        .find(|p| p.join(GAME.exe).is_file())
        .context("Cannot locate REPO.exe. Set REPO_DIR to the game folder.")?
        .canonicalize()?)
}
fn field<'a>(l: &'a str, k: &str) -> Option<&'a str> {
    let mut s = l.split('"');
    if s.nth(1)? == k { s.nth(1) } else { None }
}
#[derive(Deserialize, Clone)]
pub struct Package {
    pub full_name: String,
    pub versions: Vec<Version>,
    pub is_deprecated: bool,
    pub categories: Vec<String>,
    pub rating_score: i64,
}
#[derive(Deserialize, Clone)]
pub struct Version {
    pub version_number: String,
    pub description: String,
    pub dependencies: Vec<String>,
    pub file_size: u64,
    pub is_active: bool,
}
#[derive(Debug)]
struct Gone(String);
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Archive unavailable at {}", self.0)
    }
}
impl std::error::Error for Gone {}
#[derive(Debug)]
pub struct MissingArchive(pub String);
impl std::fmt::Display for MissingArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "No archive for {}", self.0)
    }
}
impl std::error::Error for MissingArchive {}
pub type Catalog = Map<String, Package>;
pub(crate) fn download(url: &str, path: &Path) -> Result<()> {
    let s = Command::new("curl")
        .args([
            "-q",
            "--proto",
            "=https",
            "-fsSL",
            "--compressed",
            "--write-out",
            "%{http_code}",
            "--retry",
            "2",
            "--max-time",
            "180",
            "--max-filesize",
            "536870912",
            "-o",
        ])
        .arg(path)
        .arg(url)
        .output()?;
    if s.status.code() == Some(22) && matches!(s.stdout.as_slice(), b"404" | b"410") {
        return Err(anyhow::Error::new(Gone(url.to_owned())));
    }
    ensure!(
        s.status.success(),
        "Download failed for {url} {}",
        String::from_utf8_lossy(&s.stderr)
    );
    Ok(())
}
pub fn catalog(refresh: bool) -> Result<Catalog> {
    let dir = home().join(".cache/repo-manager");
    fs::create_dir_all(&dir)?;
    let file = dir.join("catalog.json");
    let tmp = tempfile::NamedTempFile::new_in(&dir)?;
    let fetch = refresh || !file.exists();
    if fetch {
        download(
            &format!("https://thunderstore.io/c/{}/api/v1/package/", GAME.slug),
            tmp.path(),
        )?
    }
    let items: Vec<Package> =
        serde_json::from_slice(&fs::read(if fetch { tmp.path() } else { &file })?)?;
    ensure!(!items.is_empty(), "Empty catalog");
    if fetch {
        tmp.persist(file)?;
    }
    Ok(items
        .into_iter()
        .filter(|p| !p.versions.is_empty())
        .map(|p| (p.full_name.clone(), p))
        .collect())
}
pub(crate) const LOADER: &str = "BepInEx-BepInExPack";
pub(crate) fn alias(n: &str) -> &str {
    match n {
        "bbepis-BepInExPack" => LOADER,
        "nickklmao-MenuLib" => "REPOModding-MenuLib",
        "nickklmao-REPOConfig" => "REPOModding-REPOConfig",
        _ => n,
    }
}
fn deps(v: &Version) -> Result<Vec<String>> {
    v.dependencies
        .iter()
        .map(|d| Ok(alias(d.rsplit_once('-').context("Invalid dependency")?.0).to_string()))
        .collect()
}
pub fn plan(c: &Catalog, roots: &[String]) -> Result<Vec<String>> {
    let mut todo = roots.to_vec();
    todo.push(LOADER.into());
    let mut seen = Set::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(n.clone()) {
            continue;
        }
        ensure!(seen.len() <= 200, "More than 200 packages");
        ensure!(
            !matches!(n.as_str(), "ebkr-r2modman" | "Kesomannen-GaleModManager"),
            "External mod manager unsupported"
        );
        let p = c.get(&n).with_context(|| format!("Missing package {n}"))?;
        ensure!(!p.is_deprecated, "Deprecated package {n}");
        let v = &p.versions[0];
        ensure!(v.is_active, "Inactive release of {n}");
        for dep in &v.dependencies {
            let (id, version) = dep.rsplit_once('-').context("Malformed dependency")?;
            let id = alias(id);
            let required = semver::Version::parse(version)
                .with_context(|| format!("Invalid requirement {dep}"))?;
            let available = c
                .get(id)
                .with_context(|| format!("{n} needs unavailable package {id}"))?;
            let latest = semver::Version::parse(&available.versions[0].version_number)?;
            ensure!(
                latest >= required,
                "{n} needs {id} {required} or later, available {latest}"
            );
            todo.push(id.to_owned());
        }
    }
    Ok(seen.into_iter().collect())
}
#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Record {
    pub version: String,
    pub files: Map<P, String>,
    pub deps: Vec<String>,
}
pub type State = Map<String, Record>;
pub fn needs_install(g: &Path, c: &Catalog, db: &State, id: &str) -> bool {
    if id == LOADER {
        return !loader(g);
    }
    !db.get(id).is_some_and(|r| {
        r.version == c[id].versions[0].version_number && r.files.keys().all(|f| g.join(f).is_file())
    })
}
const DB: &str = ".repo-manager.json";
pub fn state(g: &Path) -> Result<State> {
    if g.join(DB).try_exists()? {
        Ok(serde_json::from_slice(&fs::read(g.join(DB))?)?)
    } else {
        Ok(State::new())
    }
}
pub(crate) fn hash(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(p)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn safe(g: &Path, p: &Path) -> Result<()> {
    ensure!(!p.as_os_str().is_empty(), "Empty path");
    let mut q = g.to_owned();
    for part in p.components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "Unsafe path"
        );
        q.push(part);
        ensure!(!q.is_symlink(), "Symlink at {}", q.display());
    }
    Ok(())
}
fn target(n: &str, s: &str) -> Result<Option<P>> {
    ensure!(
        !s.starts_with('/')
            && !s.contains([':', '\\'])
            && !s.split('/').any(|x| matches!(x, "." | ".." | "")),
        "Unsafe archive entry {s}"
    );
    if n == LOADER {
        return Ok(s
            .strip_prefix("BepInExPack/")
            .filter(|x| {
                x.starts_with("BepInEx/")
                    || matches!(
                        *x,
                        "winhttp.dll" | "doorstop_config.ini" | ".doorstop_version"
                    )
            })
            .map(P::from));
    }
    let lower = s.to_lowercase();
    if matches!(
        lower.as_str(),
        "icon.png"
            | "readme.md"
            | "manifest.json"
            | "changelog.md"
            | "license"
            | "license.txt"
            | "license.md"
            | "thumbs.db"
    ) {
        return Ok(None);
    }
    let s = if lower.starts_with("bepinex/") {
        &s[8..]
    } else {
        s
    };
    let mut path = P::from("BepInEx");
    let (folder, tail) = s.split_once('/').unwrap_or(("", s));
    match folder.to_lowercase().as_str() {
        "plugins" | "patchers" => path.push(folder.to_lowercase()),
        "config" => return Ok(Some(path.join("config").join(tail))),
        "core" | "monomod" => bail!("Unsupported loader component in {n}"),
        _ => return Ok(Some(path.join("plugins").join(n).join(s))),
    }
    Ok(Some(path.join(n).join(tail)))
}
pub fn dlls(dir: &Path) -> Result<Vec<P>> {
    let mut out = vec![];
    if !dir.exists() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        let ty = e.file_type()?;
        if ty.is_dir() {
            out.extend(dlls(&e.path())?)
        } else if e
            .path()
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
        {
            out.push(e.path())
        }
    }
    Ok(out)
}
pub fn loader(g: &Path) -> bool {
    [
        "winhttp.dll",
        "doorstop_config.ini",
        "BepInEx/core/BepInEx.Preloader.dll",
    ]
    .iter()
    .all(|f| g.join(f).is_file())
}
#[cfg(test)]
fn apply(g: &Path, c: &Catalog, roots: &[String], remove: bool) -> Result<String> {
    apply_review(g, c, roots, remove, |_| true)
}
pub fn apply_review(
    g: &Path,
    c: &Catalog,
    roots: &[String],
    remove: bool,
    review: impl FnOnce(crate::compat::Report) -> bool,
) -> Result<String> {
    apply_change(
        g,
        c,
        if remove { &[] } else { roots },
        if remove { roots } else { &[] },
        false,
        review,
    )
}
pub const MOD_DIRS: [&str; 2] = ["BepInEx/plugins", "BepInEx/patchers"];
pub fn replace_profile(
    g: &Path,
    c: &Catalog,
    roots: &[String],
    review: impl FnOnce(crate::compat::Report) -> bool,
) -> Result<String> {
    ensure!(!roots.is_empty(), "Empty import");
    apply_change(g, c, roots, &[], true, review)
}
pub(crate) fn apply_change(
    g: &Path,
    c: &Catalog,
    roots: &[String],
    prune: &[String],
    replace: bool,
    review: impl FnOnce(crate::compat::Report) -> bool,
) -> Result<String> {
    ensure!(g.join(GAME.exe).is_file(), "Invalid game folder");
    use std::os::unix::fs::OpenOptionsExt;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(g.join(".repo-manager.lock"))?;
    lock.try_lock().context("Another install is running")?;
    ensure!(
        cfg!(test)
            || !Command::new("pgrep")
                .args(["-ix", "REPO.exe"])
                .output()?
                .status
                .success(),
        "Close R.E.P.O. first"
    );
    let mut db = state(g)?;
    if replace {
        for dir in MOD_DIRS {
            safe(g, Path::new(dir))?;
            ensure!(
                !g.join(dir).exists() || g.join(dir).is_dir(),
                "Expected a directory at {dir}"
            );
        }
        db.retain(|id, _| id == LOADER && loader(g));
    }
    let stage = tempfile::tempdir_in(g)?;
    let mut old = Set::new();
    let mut new = Set::new();
    let install = if roots.is_empty() {
        vec![]
    } else {
        plan(c, roots)?
    };
    ensure!(
        !install.iter().any(|n| prune.contains(n)),
        "Cannot remove a required mod"
    );
    let names = prune.iter().cloned().chain(install);
    let mut total = 0u64;
    for n in names {
        let remove = prune.contains(&n);
        ensure!(
            !n.is_empty()
                && n.chars()
                    .all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '-'),
            "Invalid name"
        );
        if remove {
            ensure!(n != LOADER, "Keep the loader installed");
            for (owner, r) in &db {
                ensure!(
                    prune.contains(owner) || !r.deps.contains(&n),
                    "Required by {owner}"
                )
            }
        } else if n == LOADER && loader(g) {
            continue;
        }
        if let Some(r) = db.remove(&n) {
            for (p, d) in &r.files {
                safe(g, p)?;
                ensure!(
                    p.starts_with("BepInEx/plugins") || p.starts_with("BepInEx/patchers"),
                    "Unexpected managed path"
                );
                if g.join(p).exists() {
                    ensure!(
                        hash(&g.join(p))? == *d,
                        "Modified file {}. Back it up and move it first.",
                        p.display()
                    );
                    old.insert(p.clone());
                }
            }
            if !remove
                && r.version == c[&n].versions[0].version_number
                && r.files.keys().all(|p| g.join(p).exists())
            {
                for p in r.files.keys() {
                    old.remove(p);
                }
                db.insert(n, r);
                continue;
            }
        } else {
            ensure!(!remove, "Unknown mod")
        }
        if remove {
            continue;
        }
        let v = &c[&n].versions[0];
        let ver = &v.version_number;
        ensure!(
            ver.chars().all(|x| x.is_ascii_digit() || x == '.') && ver != "..",
            "Invalid version"
        );
        let (owner, name) = n.split_once('-').context("Invalid package name")?;
        let tmp = tempfile::NamedTempFile::new_in(stage.path())?;
        download(
            &format!("https://thunderstore.io/package/download/{owner}/{name}/{ver}/"),
            tmp.path(),
        )
        .map_err(|e| {
            if e.is::<Gone>() {
                anyhow::Error::new(MissingArchive(n.clone()))
            } else {
                e
            }
        })?;
        let mut zip = zip::ZipArchive::new(fs::File::open(tmp.path())?)?;
        let mut rec = Record {
            version: ver.clone(),
            deps: deps(v)?,
            ..Default::default()
        };
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            if f.is_dir() {
                continue;
            }
            ensure!(!f.is_symlink(), "Archive contains symlink");
            let Some(p) = target(&n, f.name())? else {
                continue;
            };
            safe(g, &p)?;
            let config = p.starts_with("BepInEx/config");
            if config && g.join(&p).exists() {
                continue;
            }
            ensure!(new.insert(p.clone()), "Duplicate file {}", p.display());
            total += f.size().min(3_000_000_000);
            ensure!(
                total <= 2_000_000_000 && new.len() < 20000,
                "Install too large"
            );
            let dst = stage.path().join(&p);
            fs::create_dir_all(dst.parent().unwrap())?;
            let size = f.size();
            ensure!(
                std::io::copy(
                    &mut (&mut f).take(size + 1),
                    &mut fs::File::create_new(&dst)?
                )? == size,
                "Invalid file size"
            );
            if n != LOADER && !config {
                rec.files.insert(p, hash(&dst)?);
            }
        }
        ensure!(
            n == LOADER || !rec.files.is_empty() || !rec.deps.is_empty(),
            "No usable files for {n}"
        );
        db.insert(n, rec);
    }
    let existing = if replace {
        vec![]
    } else {
        dlls(&g.join("BepInEx/plugins"))?
    };
    let mut dll_names = Set::new();
    for p in &new {
        ensure!(
            !g.join(p).exists()
                || old.contains(p)
                || (replace && MOD_DIRS.iter().any(|dir| p.starts_with(dir))),
            "Existing file {} prevents install",
            p.display()
        );
        if p.starts_with("BepInEx/plugins")
            && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))
        {
            let file = p.file_name().unwrap();
            ensure!(
                dll_names.insert(file.to_ascii_lowercase()),
                "Duplicate DLL {:?}",
                file
            );
            for q in &existing {
                if q.file_name().unwrap().eq_ignore_ascii_case(file) {
                    let rel = q.strip_prefix(g)?;
                    if rel == Path::new("BepInEx/plugins/MenuLib.dll")
                        && p.starts_with("BepInEx/plugins/REPOModding-MenuLib")
                    {
                        safe(g, rel)?;
                        old.insert(rel.to_owned());
                    }
                    ensure!(
                        old.contains(rel),
                        "Manual copy at {}. Move it outside BepInEx first.",
                        rel.display()
                    );
                }
            }
        }
    }
    if !roots.is_empty() && !loader(g) {
        ensure!(loader(stage.path()), "Incomplete loader package")
    }
    if !roots.is_empty()
        && new.iter().any(|path| {
            path.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
                && path.starts_with("BepInEx/plugins")
        })
    {
        let report = crate::compat::scan_folder(g, stage.path());
        if !report.scanned || !report.issues.is_empty() {
            ensure!(review(report), "Cancelled before changing game files");
        }
    }
    safe(g, Path::new(DB))?;
    fs::File::create_new(stage.path().join(DB))?.write_all(&serde_json::to_vec_pretty(&db)?)?;
    new.insert(DB.into());
    if g.join(DB).exists() {
        old.insert(DB.into());
    }
    ensure!(
        cfg!(test)
            || !Command::new("pgrep")
                .args(["-ix", "REPO.exe"])
                .output()?
                .status
                .success(),
        "Close R.E.P.O. first"
    );
    if replace {
        // Swap whole trees so loose files, assets and previously unmanaged mods leave together.
        for dir in MOD_DIRS {
            let dir = Path::new(dir);
            fs::create_dir_all(stage.path().join(dir))?;
            new.retain(|path| !path.starts_with(dir));
            new.insert(dir.to_owned());
            if g.join(dir).exists() {
                old.insert(dir.to_owned());
            }
        }
    }
    let backup = tempfile::Builder::new()
        .prefix(".repo-backup-")
        .tempdir_in(g)?
        .keep();
    fs::write(backup.join("added.json"), serde_json::to_vec(&new)?)?;
    let mut moved = vec![];
    let mut added = vec![];
    let res = (|| -> Result<()> {
        for p in &old {
            let b = backup.join(p);
            fs::create_dir_all(b.parent().unwrap())?;
            fs::rename(g.join(p), b)?;
            moved.push(p);
        }
        for p in &new {
            let t = g.join(p);
            fs::create_dir_all(t.parent().unwrap())?;
            if replace && MOD_DIRS.iter().any(|d| p == Path::new(d)) {
                fs::rename(stage.path().join(p), &t)?;
            } else {
                fs::hard_link(stage.path().join(p), &t)?;
            }
            added.push(t);
        }
        Ok(())
    })();
    if let Err(e) = res {
        for t in added.into_iter().rev() {
            if t.is_dir() {
                let _ = fs::rename(&t, stage.path().join(t.strip_prefix(g)?));
            } else {
                let _ = fs::remove_file(t);
            }
        }
        for p in moved {
            let _ = fs::rename(backup.join(p), g.join(p));
        }
        bail!("{e}. Check backup {}", backup.display())
    }
    Ok(format!("Done • Backup in {}", backup.display()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolution() -> Result<()> {
        let mut c = Catalog::new();
        for (name, deps) in [
            (LOADER, vec![]),
            ("A-Mod", vec!["B-Mod-1.0.0", "C-Mod-1.0.0"]),
            ("B-Mod", vec!["C-Mod-1.0.0"]),
            ("C-Mod", vec!["A-Mod-1.0.0"]),
        ] {
            c.insert(
                name.to_string(),
                Package {
                    full_name: name.into(),
                    versions: vec![Version {
                        version_number: "1.0.0".into(),
                        description: String::new(),
                        dependencies: deps.into_iter().map(String::from).collect(),
                        file_size: 0,
                        is_active: true,
                    }],
                    is_deprecated: false,
                    categories: vec![],
                    rating_score: 0,
                },
            );
        }
        let roots = ["A-Mod".to_owned()];
        assert_eq!(plan(&c, &roots)?.len(), 4);
        c.get_mut("C-Mod").unwrap().is_deprecated = true;
        assert!(
            plan(&c, &roots)
                .unwrap_err()
                .to_string()
                .contains("Deprecated")
        );
        c.get_mut("C-Mod").unwrap().is_deprecated = false;
        c.get_mut("C-Mod").unwrap().versions[0].version_number = "0.9.0".into();
        assert!(
            plan(&c, &roots)
                .unwrap_err()
                .to_string()
                .contains("or later")
        );
        c.remove("C-Mod");
        assert!(plan(&c, &roots).is_err());
        Ok(())
    }
    #[test]
    #[ignore]
    fn staged_review() -> Result<()> {
        let c = catalog(false)?;
        let temp = tempfile::tempdir()?;
        let g = temp.path();
        fs::write(g.join("REPO.exe"), "")?;
        std::os::unix::fs::symlink(detect()?.join("REPO_Data"), g.join("REPO_Data"))?;
        let roots = ["SeroRonin-ItemBundles".into()];
        let packages = plan(&c, &roots)?;
        for id in [
            LOADER,
            "REPOModding-MenuLib",
            "Zehs-REPOLib",
            "REPOModding-REPOConfig",
        ] {
            assert!(packages.iter().any(|p| p == id))
        }
        let mut message = String::new();
        let result = apply_review(g, &c, &roots, false, |msg| {
            message = msg.message();
            false
        });
        println!("Review {message} {result:?}");
        assert!(message.contains("ItemBundles"));
        assert!(
            result.is_err()
                && !g.join(DB).exists()
                && !g.join("BepInEx").exists()
                && !g.join("winhttp.dll").exists()
        );
        apply(g, &c, &roots, false)?;
        let db = state(g)?;
        for id in packages {
            assert!(db.contains_key(&id));
            assert!(!needs_install(g, &c, &db, &id));
        }
        Ok(())
    }
    #[test]
    fn paths() {
        assert!(target("A-B", "../evil").is_err());
        assert!(target("A-B", "plugins/../../outside").is_err());
        assert_eq!(
            target("A-B", "BepInEx/plugins/a.dll").unwrap().unwrap(),
            Path::new("BepInEx/plugins/A-B/a.dll")
        );
    }
    #[test]
    #[ignore]
    fn live() -> Result<()> {
        let c = catalog(false)?;
        let t = tempfile::tempdir()?;
        let g = t.path();
        fs::write(g.join(GAME.exe), "")?;
        let roots = ["REPOModding-REPOConfig".into(), "Zehs-REPOLib".into()];
        apply(g, &c, &roots, false)?;
        assert!(loader(g));
        assert_eq!(state(g)?.len(), 4);
        let mut outdated = state(g)?;
        outdated.get_mut("Zehs-REPOLib").unwrap().version = "0.1".into();
        fs::write(g.join(DB), serde_json::to_vec(&outdated)?)?;
        apply(g, &c, &roots, false)?;
        assert_eq!(
            state(g)?["Zehs-REPOLib"].version,
            c["Zehs-REPOLib"].versions[0].version_number
        );
        let file = g.join("BepInEx/plugins/Zehs-REPOLib/REPOLib.dll");
        let original = fs::read(&file)?;
        fs::write(&file, "local change")?;
        assert!(apply(g, &c, &roots, true).is_err());
        assert_eq!(fs::read(&file)?, b"local change");
        fs::write(file, original)?;
        assert!(apply(g, &c, &["REPOModding-MenuLib".into()], true).is_err());
        apply(g, &c, &roots, true)?;
        assert_eq!(state(g)?.len(), 2);
        let test = tempfile::tempdir()?;
        let fresh = test.path();
        for file in [
            "REPO.exe",
            "winhttp.dll",
            "doorstop_config.ini",
            "BepInEx/core/BepInEx.Preloader.dll",
        ] {
            fs::create_dir_all(fresh.join(file).parent().unwrap())?;
            fs::copy(g.join(file), fresh.join(file))?;
        }
        let g = fresh;
        fs::create_dir_all(g.join("BepInEx/plugins"))?;
        fs::write(g.join("BepInEx/plugins/MenuLib.dll"), b"legacy")?;
        apply(g, &c, &roots, false)?;
        assert_eq!(state(g)?.len(), 3);
        assert!(!g.join("BepInEx/plugins/MenuLib.dll").exists());
        assert!(
            g.join("BepInEx/plugins/REPOModding-MenuLib/MenuLib.dll")
                .exists()
        );
        let config = g.join("BepInEx/config/saved.cfg");
        fs::create_dir_all(config.parent().unwrap())?;
        fs::write(&config, b"keep")?;
        for dir in MOD_DIRS {
            fs::create_dir_all(g.join(dir))?;
            fs::write(g.join(dir).join("manual.dll"), b"manual")?;
        }
        let original = fs::read(g.join(DB))?;
        let imported = ["Zehs-REPOLib".to_string()];
        assert!(replace_profile(g, &c, &imported, |_| false).is_err());
        assert_eq!(fs::read(g.join(DB))?, original);
        for dir in MOD_DIRS {
            assert!(g.join(dir).join("manual.dll").exists())
        }
        let result = replace_profile(g, &c, &imported, |_| true)?;
        let backup = Path::new(result.strip_prefix("Done • Backup in ").unwrap());
        assert_eq!(fs::read(backup.join(DB))?, original);
        for dir in MOD_DIRS {
            assert_eq!(fs::read(backup.join(dir).join("manual.dll"))?, b"manual");
            assert!(!g.join(dir).join("manual.dll").exists());
        }
        assert_eq!(fs::read(config)?, b"keep");
        assert_eq!(state(g)?.len(), 1);
        assert!(g.join("BepInEx/plugins/Zehs-REPOLib/REPOLib.dll").exists());
        assert!(!g.join("BepInEx/plugins/REPOModding-MenuLib").exists());
        Ok(())
    }
}
