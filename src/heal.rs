// Keep unavailable releases separate from temporary network and filesystem failures.
use crate::{
    compat::Report,
    engine::*,
    sharing::{Picks, Prepared, Selection},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet as Set, path::Path};
type Names = Set<String>;

fn select(cat: &mut Catalog, picks: &Picks) {
    for (name, version) in picks {
        if let Some(p) = cat.get_mut(name)
            && let Some(i) = p
                .versions
                .iter()
                .position(|v| v.is_active && v.version_number == *version)
        {
            p.versions.swap(0, i);
        }
    }
}
fn current(cat: &Catalog) -> Catalog {
    let mut result = cat.clone();
    for p in result.values_mut() {
        if let Some(i) = p
            .versions
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_active)
            .max_by_key(|(_, v)| semver::Version::parse(&v.version_number).ok())
            .map(|(i, _)| i)
        {
            p.versions.swap(0, i);
        }
    }
    result
}
// Preserve shared versions when possible. Retry a broken graph at published versions
// before excluding a root. An unavailable dependency excludes its consumers too.
fn resolve(
    c: &Catalog,
    pins: &Picks,
    roots: &Names,
    notes: &mut Vec<String>,
) -> Result<(Catalog, Vec<String>, Names)> {
    ensure!(roots.len() <= 200, "Too many packages");
    let latest = current(c);
    let mut chosen = latest.clone();
    select(&mut chosen, pins);
    plan(&latest, &[]).context("BepInEx is unavailable. No mods changed")?;
    for n in roots {
        let single = std::slice::from_ref(n);
        if plan(&chosen, single).is_err()
            && let Ok(ids) = plan(&latest, single)
        {
            for id in ids {
                let version = &latest[&id].versions[0].version_number;
                let p = chosen.get_mut(&id).unwrap();
                let idx = p
                    .versions
                    .iter()
                    .position(|v| v.version_number == *version)
                    .unwrap();
                p.versions.swap(0, idx);
            }
        }
    }
    let mut keep = vec![];
    let mut bad = Names::new();
    for n in roots {
        match plan(&chosen, std::slice::from_ref(n)) {
            Ok(_) => keep.push(n.clone()),
            Err(e) => {
                ensure!(n != LOADER, "No usable loader");
                notes.push(format!("Skipped {n} • {e}"));
                bad.insert(n.clone());
            }
        }
    }
    if !keep.is_empty() {
        for id in plan(&chosen, &keep)? {
            let selected = &chosen[&id].versions[0].version_number;
            if let Some(old) = pins.get(&id) {
                if old != selected && !old.is_empty() {
                    notes.push(format!("{id} • {old} → {selected}"))
                }
            } else {
                notes.push(format!("Auto dependency • {id} {selected}"))
            }
        }
    }
    Ok((chosen, keep, bad))
}
pub fn profile(c: &Catalog, selection: Selection) -> Result<Prepared> {
    let mut notes = selection.notes;
    let roots = selection.picks.keys().cloned().collect();
    let (catalog, roots, _) = resolve(c, &selection.picks, &roots, &mut notes)?;
    ensure!(
        roots.iter().any(|n| n != LOADER),
        "No usable mods in this code. Current mods kept. {}",
        notes.join(" • ")
    );
    Ok(Prepared {
        catalog,
        roots,
        notes,
    })
}

fn absent(g: &Path, db: &State, id: &str) -> bool {
    if id == LOADER {
        return !loader(g);
    }
    db.get(id)
        .is_none_or(|r| r.files.keys().any(|path| !g.join(path).is_file()))
}
fn broken(g: &Path, db: &State) -> Names {
    let mut ids: Names = db
        .iter()
        .filter(|(id, r)| absent(g, db, id) || r.deps.iter().any(|d| absent(g, db, alias(d))))
        .map(|(n, _)| n.clone())
        .collect();
    if !db.is_empty() && !loader(g) {
        ids.insert(LOADER.into());
    }
    ids
}
pub fn missing(g: &Path) -> Result<usize> {
    Ok(broken(g, &state(g)?).len())
}

fn unavailable(c: &mut Catalog, err: &anyhow::Error) -> bool {
    let Some(MissingArchive(id)) = err.downcast_ref::<MissingArchive>() else {
        return false;
    };
    if id == LOADER {
        return false;
    }
    let Some(package) = c.get_mut(id) else {
        return false;
    };
    // Retry a missing pin with a newer release, never silently downgrade on 404.
    let Ok(v) = semver::Version::parse(&package.versions[0].version_number) else {
        return false;
    };
    for release in &mut package.versions {
        if semver::Version::parse(&release.version_number).is_ok_and(|n| n <= v) {
            release.is_active = false;
        }
    }
    true
}
pub fn install(
    g: &Path,
    c: &Catalog,
    roots: &[String],
    replace: bool,
    mut review: impl FnMut(Report) -> bool,
) -> Result<String> {
    let mut cat = c.clone();
    let mut names = roots.to_vec();
    let mut notes = vec![];
    for _ in 0..=roots.len() + 16 {
        let result = if replace {
            replace_profile(g, &cat, &names, &mut review)
        } else {
            apply_review(g, &cat, &names, false, &mut review)
        };
        match result {
            Ok(message) => return Ok(format!("{} {}", notes.join(" • "), message)),
            Err(e) if unavailable(&mut cat, &e) => {
                let pins = plan_pins(&cat, &names);
                let roots = names.iter().cloned().collect();
                let (updated, kept, _) = resolve(&cat, &pins, &roots, &mut notes)?;
                ensure!(
                    kept.iter().any(|n| n != LOADER),
                    "No usable mods. Current mods kept. {e}"
                );
                names = kept;
                cat = updated;
            }
            Err(e) => return Err(e),
        }
    }
    anyhow::bail!("Too many unavailable downloads. No changes applied")
}
fn plan_pins(cat: &Catalog, roots: &[String]) -> Picks {
    roots
        .iter()
        .filter_map(|n| {
            cat.get(n)
                .map(|p| (n.clone(), p.versions[0].version_number.clone()))
        })
        .collect()
}

#[cfg(test)]
pub fn repair(g: &Path, c: &Catalog) -> Result<String> {
    repair_with(g, c, |_| false)
}
pub fn repair_with(
    g: &Path,
    c: &Catalog,
    mut review: impl FnMut(Report) -> bool,
) -> Result<String> {
    let db = state(g)?;
    let broken = broken(g, &db);
    if broken.is_empty() {
        return Ok(format!(
            "Checked {} managed packages • No missing files or dependencies",
            db.len()
        ));
    }
    let pins = db
        .iter()
        .map(|(n, r)| (n.clone(), r.version.clone()))
        .collect();
    let mut cat = c.clone();
    for _ in 0..=db.len() + 16 {
        let mut notes = vec![];
        let (mut selected, mut keep, mut remove) = resolve(&cat, &pins, &broken, &mut notes)?;
        // Only packages already broken locally can seed a removal. Follow recorded
        // reverse dependencies so nothing is left depending on a removed package.
        loop {
            let count = remove.len();
            for (id, r) in &db {
                if r.deps.iter().any(|dep| remove.contains(alias(dep))) && !keep.contains(id) {
                    remove.insert(id.clone());
                }
            }
            if count == remove.len() {
                break;
            }
        }
        ensure!(!remove.contains(LOADER), "Cannot remove the loader");
        keep.retain(|id| !remove.contains(id));
        let prune: Vec<_> = remove.into_iter().collect();
        let result = apply_change(g, &selected, &keep, &prune, false, &mut review);
        match result {
            Ok(msg) => {
                return Ok(format!(
                    "Repaired {} • Removed {} • {msg}",
                    if keep.is_empty() {
                        "none".to_string()
                    } else {
                        keep.join(", ")
                    },
                    if prune.is_empty() {
                        "none".to_string()
                    } else {
                        prune.join(", ")
                    }
                ));
            }
            Err(e) if unavailable(&mut selected, &e) => {
                cat = selected;
            }
            Err(e) => return Err(e),
        }
    }
    anyhow::bail!("Too many unavailable downloads. No changes applied")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn pkg(name: &str, deps: &[&str]) -> Package {
        Package {
            full_name: name.into(),
            is_deprecated: false,
            categories: vec![],
            rating_score: 0,
            versions: vec![Version {
                version_number: "1.0.0".into(),
                description: String::new(),
                dependencies: deps.iter().map(|s| s.to_string()).collect(),
                file_size: 0,
                is_active: true,
            }],
        }
    }
    fn sample() -> Catalog {
        [
            pkg(LOADER, &[]),
            pkg("Test-Good", &[]),
            pkg("Test-Broken", &["Test-Unknown-1.0.0"]),
            pkg("Test-Parent", &["Test-Broken-1.0.0"]),
        ]
        .into_iter()
        .map(|p| (p.full_name.clone(), p))
        .collect()
    }
    fn selection(ids: &[&str]) -> Selection {
        Selection {
            picks: ids
                .iter()
                .map(|id| (id.to_string(), "1.0.0".into()))
                .collect(),
            notes: vec![],
        }
    }
    #[test]
    fn skips_only_unavailable() {
        let c = sample();
        let p = profile(
            &c,
            selection(&["Test-Parent", "Test-Broken", "Test-Unknown", "Test-Good"]),
        )
        .unwrap();
        assert_eq!(p.roots, ["Test-Good"]);
        assert!(p.notes.iter().any(|s| s.contains("Test-Unknown")));
        assert!(profile(&c, selection(&[LOADER, "Test-Parent"])).is_err());
    }
    #[test]
    fn upgrades_pin_and_keeps_unrelated_versions() {
        let mut c = sample();
        let mut lib = pkg("Test-Unknown", &[]);
        let mut update = lib.versions[0].clone();
        update.version_number = "2.0.0".into();
        lib.versions.insert(0, update);
        c.insert(lib.full_name.clone(), lib);
        c.get_mut("Test-Broken").unwrap().versions[0].dependencies =
            vec!["Test-Unknown-2.0.0".into()];
        let mut input = selection(&["Test-Good", "Test-Unknown", "Test-Broken"]);
        input.picks.insert("Test-Good".into(), "0.1.0".into());
        let p = profile(&c, input).unwrap();
        assert_eq!(p.roots.len(), 3);
        assert_eq!(
            p.catalog["Test-Unknown"].versions[0].version_number,
            "2.0.0"
        );
        assert!(p.notes.iter().any(|n| n.contains("0.1.0 → 1.0.0")));
    }
    #[test]
    fn transient_errors_never_trigger_pruning() {
        let mut c = sample();
        assert!(!unavailable(
            &mut c,
            &anyhow::anyhow!("Connection timed out")
        ));
        assert!(!unavailable(&mut c, &anyhow::anyhow!("Permission denied")));
        assert!(!unavailable(
            &mut c,
            &anyhow::Error::new(MissingArchive(LOADER.into()))
        ));
        assert!(unavailable(
            &mut c,
            &anyhow::Error::new(MissingArchive("Test-Good".into()))
        ));
        assert!(profile(&c, selection(&["Test-Good"])).is_err());
    }
    fn fake_game() -> Result<tempfile::TempDir> {
        let temp = tempfile::tempdir()?;
        let g = temp.path();
        for f in [
            "REPO.exe",
            "BepInEx/core/BepInEx.Preloader.dll",
            "winhttp.dll",
            "doorstop_config.ini",
            "BepInEx/plugins/manual.dll",
            "BepInEx/config/local.cfg",
        ] {
            fs::create_dir_all(g.join(f).parent().unwrap())?;
            fs::write(g.join(f), "original")?;
        }
        Ok(temp)
    }
    #[test]
    fn removes_broken_chain_and_preserves_backup() -> Result<()> {
        let t = fake_game()?;
        let g = t.path();
        let c = sample();
        let mut db = State::new();
        for n in ["Test-Broken", "Test-Good", "Test-Parent"] {
            let path = std::path::PathBuf::from(format!("BepInEx/plugins/{n}.dll"));
            fs::write(g.join(&path), n)?;
            db.insert(
                n.into(),
                Record {
                    version: "1.0.0".into(),
                    deps: c[n].versions[0]
                        .dependencies
                        .iter()
                        .map(|s| s.rsplit_once('-').unwrap().0.into())
                        .collect(),
                    files: [(path.clone(), hash(&g.join(&path))?)].into(),
                },
            );
        }
        fs::write(g.join(".repo-manager.json"), serde_json::to_vec(&db)?)?;
        assert_eq!(missing(g)?, 1);
        let result = repair(g, &c)?;
        let b = Path::new(result.split("Backup in ").nth(1).unwrap());
        for n in ["Test-Broken", "Test-Parent"] {
            let f = format!("BepInEx/plugins/{n}.dll");
            assert!(!g.join(&f).exists());
            assert_eq!(fs::read_to_string(b.join(f))?, n);
        }
        assert_eq!(state(g)?.len(), 1);
        assert_eq!(missing(g)?, 0);
        assert_eq!(
            fs::read_to_string(g.join("BepInEx/plugins/manual.dll"))?,
            "original"
        );
        assert_eq!(
            fs::read_to_string(g.join("BepInEx/config/local.cfg"))?,
            "original"
        );
        assert!(g.join("BepInEx/plugins/Test-Good.dll").exists());
        Ok(())
    }
    #[test]
    #[ignore]
    fn live_missing_file_and_dependency() -> Result<()> {
        let t = fake_game()?;
        let g = t.path();
        let c = catalog(false)?;
        let roots = ["REPOModding-REPOConfig".to_owned()];
        apply_review(g, &c, &roots, false, |_| true)?;
        let mut db = state(g)?;
        let lib = db.remove("REPOModding-MenuLib").unwrap();
        for p in lib.files.keys() {
            fs::remove_file(g.join(p))?;
        }
        fs::write(g.join(".repo-manager.json"), serde_json::to_vec(&db)?)?;
        std::os::unix::fs::symlink(detect()?.join("REPO_Data"), g.join("REPO_Data"))?;
        assert!(missing(g)? > 0);
        repair(g, &c)?;
        assert_eq!(missing(g)?, 0);
        for (path, digest) in &lib.files {
            assert_eq!(&hash(&g.join(path))?, digest);
        }
        let one = lib.files.keys().next().unwrap();
        fs::remove_file(g.join(one))?;
        repair(g, &c)?;
        assert_eq!(missing(g)?, 0);
        assert!(g.join(one).is_file());
        Ok(())
    }
}
