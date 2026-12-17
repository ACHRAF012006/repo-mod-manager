use crate::engine::dlls;
use anyhow::Result;
use dotnetdll::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

type Api = BTreeMap<String, BTreeSet<String>>;
fn read(bytes: &[u8]) -> Result<Resolution<'_>> {
    Ok(Resolution::parse(
        bytes,
        ReadOptions::new()
            .with_lazy_method_bodies(true)
            .with_lazy_attributes(true),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?)
}
fn index(path: &Path) -> Result<Api> {
    let data = fs::read(path)?;
    let asm = read(&data)?;
    let mut api = Api::new();
    for t in &asm.type_definitions {
        let set = api.entry(t.type_name()).or_default();
        for m in &t.methods {
            set.insert(format!("{}/{}", m.name, m.signature.parameters.len()));
        }
        for f in &t.fields {
            set.insert(f.name.to_string());
        }
    }
    Ok(api)
}
fn check(api: &Api, path: &Path) -> Result<Vec<String>> {
    let data = fs::read(path)?;
    let asm = read(&data)?;
    let mut missing = BTreeSet::new();
    let mut inspect = |parent: &MethodType, member: String| {
        let Some(BaseType::Type {
            source: TypeSource::User(UserType::Reference(idx)),
            ..
        }) = parent.as_base()
        else {
            return;
        };
        let ty = &asm[*idx];
        let ResolutionScope::Assembly(a) = ty.scope else {
            return;
        };
        if asm[a].name != "Assembly-CSharp" {
            return;
        }
        let name = ty.type_name();
        if let Some(set) = api.get(&name) {
            if !set.contains(&member) {
                missing.insert(format!("{name}.{member}"));
            }
        } else {
            missing.insert(format!("type {name}"));
        }
    };
    for m in &asm.method_references {
        if let MethodReferenceParent::Type(t) = &m.parent
            && !m.name.starts_with("get_")
            && !m.name.starts_with("set_")
            && !m.name.starts_with("add_")
            && !m.name.starts_with("remove_")
        {
            inspect(t, format!("{}/{}", m.name, m.signature.parameters.len()));
        }
    }
    for f in &asm.field_references {
        if let FieldReferenceParent::Type(t) = &f.parent {
            inspect(t, f.name.to_string())
        }
    }
    Ok(missing.into_iter().collect())
}
#[derive(Default, Debug)]
pub struct Report {
    pub issues: BTreeMap<PathBuf, String>,
    pub version: String,
    pub scanned: bool,
}
pub fn scan(game: &Path) -> Report {
    scan_folder(game, game)
}
pub fn scan_folder(game: &Path, root: &Path) -> Report {
    let mut r = Report::default();
    let data = game.join("REPO_Data");
    if let Ok(b) = fs::read(data.join("globalgamemanagers")) {
        let versions = b
            .split(|x| !x.is_ascii_graphic())
            .filter(|s| s.starts_with(b"0.") && s.len() < 16)
            .filter_map(|s| std::str::from_utf8(s).ok())
            .filter(|s| semver::Version::parse(s).is_ok())
            .collect::<BTreeSet<_>>();
        if versions.len() == 1 {
            r.version = versions.first().unwrap().to_string()
        }
    }
    let Ok(Ok(api)) = std::panic::catch_unwind(|| index(&data.join("Managed/Assembly-CSharp.dll")))
    else {
        return r;
    };
    r.scanned = true;
    for path in dlls(&root.join("BepInEx/plugins")).unwrap_or_default() {
        let msg = match std::panic::catch_unwind(|| check(&api, &path)) {
            Ok(Ok(v)) if v.is_empty() => continue,
            Ok(Ok(v)) => format!(
                "Possible incompatibility • Missing game references: {}",
                v.join(", ")
            ),
            _ => "Compatibility unknown • Could not read DLL metadata".into(),
        };
        r.issues
            .insert(path.strip_prefix(root).unwrap().into(), msg);
    }
    r
}
#[test]
#[ignore]
fn local() {
    let report = scan(&crate::engine::detect().unwrap());
    println!("{report:#?}");
    assert!(report.scanned);
}

impl Report {
    pub fn message(&self) -> String {
        if !self.scanned {
            "Game metadata unavailable. Compatibility could not be checked.".to_owned()
        } else {
            self.issues
                .iter()
                .map(|(path, reason)| format!("{}\n{}", path.display(), reason))
                .collect::<Vec<_>>()
                .join("\n\n")
        }
    }
}
