use crate::engine::*;
use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
};
use uuid::Uuid;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const API: &str = "https://thunderstore.io/api/experimental/legacyprofile";
const PREFIX: &str = "REPO1-";
const HEADER: &str = "#r2modman\n";
const LIMIT: u64 = 8 * 1024 * 1024;
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    profile_name: String,
    #[serde(default)]
    community: Option<String>,
    mods: Vec<Entry>,
}
#[derive(Serialize, Deserialize, Debug)]
struct Entry {
    name: String,
    #[serde(alias = "versionNumber")]
    version: Number,
    #[serde(default = "enabled")]
    enabled: bool,
}
fn enabled() -> bool {
    true
}
#[derive(Serialize, Deserialize, Debug)]
struct Number {
    major: u64,
    minor: u64,
    patch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pre: Option<String>,
}
pub type Picks = Map<String, String>;
pub struct Selection {
    pub picks: Picks,
    pub notes: Vec<String>,
}
pub struct Prepared {
    pub catalog: Catalog,
    pub roots: Vec<String>,
    pub notes: Vec<String>,
}
fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|x| x.to_ascii_lowercase())
        .collect()
}
fn hashes(id: &str, version: &str) -> Result<Set<String>> {
    let (owner, name) = id.split_once('-').context("Bad package")?;
    ensure!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && semver::Version::parse(version).is_ok(),
        "Invalid package"
    );
    let tmp = tempfile::NamedTempFile::new()?;
    download(
        &format!("https://thunderstore.io/package/download/{owner}/{name}/{version}/"),
        tmp.path(),
    )?;
    let mut archive = ZipArchive::new(fs::File::open(tmp.path())?)?;
    let mut out = Set::new();
    let mut budget = 64 * 1024 * 1024u64;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i)?;
        if !f.name().to_ascii_lowercase().ends_with(".dll") {
            continue;
        }
        ensure!(f.size() <= budget, "DLL too large");
        let mut h = Sha256::new();
        let len = std::io::copy(&mut (&mut f).take(budget + 1), &mut h)?;
        ensure!(len <= budget, "Too large");
        budget -= len;
        out.insert(format!("{:x}", h.finalize()));
    }
    Ok(out)
}
pub fn discover(game: &Path, c: &Catalog, manual: bool) -> Result<Selection> {
    let db = state(game)?;
    let mut picks = Picks::new();
    let mut notes = vec![];
    let mut managed = Set::new();
    for (name, rec) in db {
        managed.extend(rec.files.keys().map(|p| game.join(p)));
        if rec.files.keys().all(|p| game.join(p).is_file()) && c.contains_key(&name) {
            picks.insert(name, rec.version);
        } else {
            notes.push(format!("Skipped incomplete or unavailable {name}"));
        }
    }
    let mut files = Map::new();
    for file in dlls(&game.join("BepInEx/plugins"))? {
        if !managed.contains(&file) {
            files.insert(
                hash(&file)?,
                file.file_name().unwrap().to_string_lossy().into_owned(),
            );
        }
    }
    if manual && !files.is_empty() {
        let log = fs::read_to_string(game.join("BepInEx/LogOutput.log")).unwrap_or_default();
        let mut budget = 120_000_000u64;
        let mut count = 0;
        let mut candidates = Set::new();
        for line in log
            .lines()
            .filter(|l| l.contains(":   BepInEx]"))
            .take(3000)
        {
            if let Some((plugin, ver)) = line
                .split_once("Loading [")
                .or_else(|| line.split_once("Could not load ["))
                .and_then(|(_, s)| s.split_once(']'))
                .and_then(|(s, _)| s.rsplit_once(' '))
            {
                candidates.insert((plugin.to_owned(), ver.to_owned()));
            }
        }
        let plugins = game.join("BepInEx/plugins");
        let mut dirs = Set::from([plugins.clone()]);
        for dll in dlls(&plugins)? {
            if let Some(dir) = dll.parent() {
                dirs.insert(dir.to_owned());
            }
        }
        for dir in dirs {
            let file = dir.join("manifest.json");
            if file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 65536)
                && let Ok(data) = fs::read(file)
                && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&data)
                && let (Some(n), Some(v)) = (json["name"].as_str(), json["version_number"].as_str())
            {
                candidates.insert((n.into(), v.into()));
            }
        }
        for (plugin, ver) in candidates.into_iter().take(300) {
            let key = normalized(&plugin);
            if key.is_empty() {
                continue;
            }
            for (id, p) in c {
                if p.is_deprecated
                    || !id
                        .split_once('-')
                        .is_some_and(|(_, n)| normalized(n) == key)
                {
                    continue;
                }
                let Some(v) = p
                    .versions
                    .iter()
                    .find(|x| x.version_number == ver && x.is_active)
                else {
                    continue;
                };
                if count >= 50 || v.file_size > budget {
                    continue;
                }
                budget -= v.file_size;
                count += 1;
                if let Ok(set) = hashes(id, &ver) {
                    let mut matched = false;
                    for h in set {
                        matched |= files.remove(&h).is_some();
                    }
                    if matched {
                        picks.insert(id.clone(), ver.clone());
                    }
                }
            }
        }
    }
    notes.extend(
        files
            .values()
            .map(|name| format!("Excluded manual file • {name}")),
    );
    Ok(Selection { picks, notes })
}
pub fn prepare(c: &Catalog, selected: Selection) -> Result<Prepared> {
    let mut cat = c.clone();
    let mut roots = vec![];
    let mut notes = selected.notes;
    for (id, ver) in selected.picks {
        let package = cat
            .get_mut(&id)
            .with_context(|| format!("{id} is unavailable in R.E.P.O. Refresh the catalog."))?;
        let idx = package
            .versions
            .iter()
            .position(|v| v.version_number == ver && v.is_active)
            .with_context(|| format!("Unavailable release {id} {ver}. Refresh the catalog."))?;
        package.versions.swap(0, idx);
        roots.push(id);
    }
    ensure!(!roots.is_empty(), "No enabled mods to import");
    let all = plan(&cat, &roots)?;
    for name in &all {
        if !roots.contains(name) {
            notes.push(format!(
                "Auto dependency • {name} {}",
                cat[name].versions[0].version_number
            ));
        }
    }
    Ok(Prepared {
        catalog: cat,
        roots,
        notes,
    })
}
pub fn archive(c: &Catalog, selected: Selection) -> Result<Vec<u8>> {
    let p = prepare(c, selected)?;
    let mut mods = vec![];
    for name in plan(&p.catalog, &p.roots)? {
        let v = semver::Version::parse(&p.catalog[&name].versions[0].version_number)?;
        mods.push(Entry {
            name,
            enabled: true,
            version: Number {
                major: v.major,
                minor: v.minor,
                patch: v.patch,
                pre: None,
            },
        });
    }
    let manifest = Manifest {
        profile_name: "REPO Friends".into(),
        community: Some(GAME.slug.into()),
        mods,
    };
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file(
        "export.r2x",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
    )?;
    z.write_all(serde_yaml_ng::to_string(&manifest)?.as_bytes())?;
    Ok(z.finish()?.into_inner())
}
fn unpack(bytes: Vec<u8>) -> Result<Selection> {
    ensure!(bytes.len() as u64 <= LIMIT, "Profile too large");
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    ensure!(zip.len() <= 4096, "Too many archived files");
    let extras = zip.len() > 1;
    let mut data = Vec::new();
    zip.by_name("export.r2x")
        .context("Missing export.r2x")?
        .take(256001)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 256000, "Manifest too large");
    let manifest: Manifest =
        serde_yaml_ng::from_slice(&data).context("Invalid profile manifest")?;
    if let Some(game) = manifest.community {
        ensure!(normalized(&game) == "repo", "This code is for another game");
    }
    ensure!(manifest.mods.len() <= 200, "More than 200 packages");
    let mut picks = Picks::new();
    let mut notes = vec![];
    if extras {
        notes.push("Profile configs and extra files will be ignored.".into())
    }
    for entry in manifest.mods {
        let id = entry.name;
        ensure!(
            id.len() <= 200
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "Invalid package name"
        );
        if !entry.enabled {
            notes.push(format!("Skipped disabled {id}"));
            continue;
        }
        if alias(&id) != id {
            notes.push(format!("Legacy {id} replaced by {}", alias(&id)));
            picks.entry(alias(&id).into()).or_default();
            continue;
        }
        let v = entry.version;
        ensure!(
            v.pre.unwrap_or_default().is_empty(),
            "Prerelease unsupported"
        );
        let ver = format!("{}.{}.{}", v.major, v.minor, v.patch);
        if let Some(old) = picks.insert(id.clone(), ver.clone()) {
            ensure!(old.is_empty() || old == ver, "Conflicting versions of {id}");
        }
    }
    Ok(Selection { picks, notes })
}
pub fn portable(data: &[u8]) -> String {
    format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(data))
}
fn request(endpoint: &str, payload: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--proto",
        "=https",
        "-fsS",
        "--max-time",
        "40",
        "--max-filesize",
        "8388608",
    ]);
    let tmp = tempfile::NamedTempFile::new()?;
    if let Some(bytes) = payload {
        fs::write(tmp.path(), bytes)?;
        cmd.args([
            "-H",
            "Content-Type: application/octet-stream",
            "--data-binary",
        ])
        .arg(format!("@{}", tmp.path().display()));
    } else {
        cmd.arg("-L");
    }
    let out = cmd.arg(format!("{API}/{endpoint}/")).output()?;
    ensure!(
        out.status.success(),
        "Thunderstore request failed. Check your connection or code. {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}
pub fn upload(data: &[u8]) -> Result<String> {
    upload_with(data, |payload| request("create", Some(payload)))
}
fn upload_with(data: &[u8], send: impl FnOnce(&[u8]) -> Result<Vec<u8>>) -> Result<String> {
    let payload = format!("{HEADER}{}", STANDARD.encode(data));
    let result: serde_json::Value = serde_json::from_slice(&send(payload.as_bytes())?)?;
    Ok(Uuid::parse_str(result["key"].as_str().context("Missing profile code")?)?.to_string())
}
pub fn import(code: &str, c: &Catalog) -> Result<Prepared> {
    import_with(code, c, |id| request(&format!("get/{id}"), None))
}
fn import_with(
    code: &str,
    c: &Catalog,
    fetch: impl FnOnce(Uuid) -> Result<Vec<u8>>,
) -> Result<Prepared> {
    let code = code.trim();
    ensure!(code.len() <= 1_000_000, "Code too long");
    let raw = if let Some(body) = code.strip_prefix(PREFIX) {
        URL_SAFE_NO_PAD
            .decode(body)
            .context("Invalid portable code")?
    } else {
        let id = Uuid::parse_str(code).context("Paste a Thunderstore UUID or REPO1- code")?;
        let data = fetch(id)?;
        let body = std::str::from_utf8(&data)?
            .strip_prefix(HEADER)
            .context("Invalid Thunderstore profile")?;
        STANDARD.decode(body.trim())?
    };
    crate::heal::profile(c, unpack(raw)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(game: &str) -> Result<Vec<u8>> {
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        z.start_file("export.r2x", SimpleFileOptions::default())?;
        write!(
            z,
            "profileName: example\ncommunity: {game}\nmods:\n  - name: Team-Mod\n    versionNumber: {{major: 1, minor: 2, patch: 3}}\n    enabled: true\n  - name: Team-Other\n    version: {{major: 1, minor: 0, patch: 0}}\n    enabled: false\n"
        )?;
        z.start_file("config/example.cfg", SimpleFileOptions::default())?;
        z.write_all(b"ignored")?;
        Ok(z.finish()?.into_inner())
    }
    #[test]
    fn reject_invalid() -> Result<()> {
        assert!(unpack(fixture("valheim")?).is_err());
        assert!(unpack(b"junk".to_vec()).is_err());
        assert!(import("REPO1-???", &Catalog::new()).is_err());
        assert!(import("https://example.com", &Catalog::new()).is_err());
        let s = unpack(fixture("repo")?)?;
        assert_eq!(s.picks.len(), 1);
        assert_eq!(s.picks["Team-Mod"], "1.2.3");
        assert_eq!(s.notes.len(), 2);
        Ok(())
    }
    #[test]
    fn uuid_round_trip() -> Result<()> {
        let mut c = Catalog::new();
        for id in ["Team-Mod", LOADER] {
            c.insert(
                id.into(),
                Package {
                    full_name: id.into(),
                    is_deprecated: false,
                    categories: vec![],
                    rating_score: 0,
                    versions: ["2.0.0", "1.2.3"]
                        .iter()
                        .map(|v| Version {
                            version_number: v.to_string(),
                            description: "".into(),
                            file_size: 0,
                            is_active: true,
                            dependencies: vec![],
                        })
                        .collect(),
                },
            );
        }
        let mut raw = Vec::new();
        let key = upload_with(&fixture("repo")?, |body| {
            raw = body.to_vec();
            Ok(br#"{"key":"0199c26b-cd3d-721f-8449-018765432100"}"#.to_vec())
        })?;
        assert!(raw.starts_with(b"#r2modman\n"));
        let result = import_with(&key, &c, |id| {
            assert_eq!(id.to_string(), key);
            Ok(raw)
        })?;
        assert_eq!(result.roots, ["Team-Mod"]);
        assert_eq!(
            result.catalog["Team-Mod"].versions[0].version_number,
            "1.2.3"
        );
        assert_eq!(c["Team-Mod"].versions[0].version_number, "2.0.0");
        Ok(())
    }
    #[test]
    #[ignore]
    fn current() -> Result<()> {
        let c = catalog(false)?;
        let selection = discover(&detect()?, &c, true)?;
        println!(
            "Selected {:?} exclusions {:?}",
            selection.picks, selection.notes
        );
        let data = archive(&c, selection)?;
        let loaded = import(&portable(&data), &c)?;
        println!("Loaded {:?}", loaded.roots);
        assert!(loaded.roots.contains(&"REPOModding-MenuLib".into()));
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("REPO.exe"), "")?;
        crate::engine::apply_review(temp.path(), &loaded.catalog, &loaded.roots, false, |_| true)?;
        assert_eq!(state(temp.path())?.len(), loaded.roots.len());

        Ok(())
    }
}
