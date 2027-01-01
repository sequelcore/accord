//! Packages: a folder of `.accord` files is one, and its `accord.toml`
//! names it and the packages it imports. A program is a root package and
//! every package it imports, checked together: each imported declaration is
//! named after its package, as `review.name`, and only a `pub` one can be
//! reached from another package.
//!
//! The standard library is a package too, `std`, which any file may import
//! without listing it. Its source is part of Accord, so it is found by that
//! place, never by a name: no package may be named `std`, so none can stand
//! in for it, and it is checked with the program like any package.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use crate::check::{Reach, check_packages};
use crate::syntax::{self, Body, Expr, Function, Program, ProviderBinding, Start, Type, With};
use crate::{Diagnostic, DiagnosticCode};

/// The file that names a package and the packages it imports.
pub const MANIFEST: &str = "accord.toml";

/// The name `import` reaches the standard library by.
pub(crate) const STANDARD: &str = "std";

/// The standard library's files, each with its source, in name order.
const STANDARD_FILES: [(&str, &str); 2] = [
    ("maybe.accord", include_str!("../std/maybe.accord")),
    ("result.accord", include_str!("../std/result.accord")),
];

/// The standard library as a package.
fn standard() -> Package {
    Package {
        name: STANDARD.to_string(),
        dependencies: Vec::new(),
        files: STANDARD_FILES
            .iter()
            .map(|(name, source)| ((*name).to_string(), (*source).to_string()))
            .collect(),
    }
}

/// A program's source: its root package, then each package it imports.
#[derive(Clone, Debug, PartialEq)]
pub struct Sources {
    /// The root package first.
    pub packages: Vec<Package>,
}

/// One package: its name, the packages it may import, and its files.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// The name its `accord.toml` gives it; empty for a root without one.
    pub name: String,
    /// The packages its `accord.toml` lists, by name.
    pub dependencies: Vec<String>,
    /// Each file's name and source, in name order.
    pub files: Vec<(String, String)>,
}

impl Package {
    /// The name a new package in a folder called `folder` gets: the folder's
    /// in lowercase, with `_` for whatever a package's name can't have. An
    /// error when that still can't name a package.
    pub fn name_for(folder: &str) -> Result<String, Diagnostic> {
        let mut name = String::new();
        for c in folder.to_lowercase().chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                name.push(c);
            } else if !name.ends_with('_') {
                name.push('_');
            }
        }
        let name = name.trim_matches('_');
        valid_name(name)?;
        Ok(name.to_string())
    }
}

impl Sources {
    /// One file's or one folder's files as a program that imports nothing.
    pub fn files(files: Vec<(String, String)>) -> Sources {
        Sources {
            packages: vec![Package {
                name: String::new(),
                dependencies: Vec::new(),
                files,
            }],
        }
    }

    /// Whether the program has packages beside its root.
    pub fn imports(&self) -> bool {
        self.packages.len() > 1
    }
}

/// What an `accord.toml` says.
struct Manifest {
    name: String,
    /// Each dependency's name and its folder, relative to the manifest's.
    dependencies: Vec<(String, String)>,
}

/// Texts that stand in for files, as an editor's open buffers do: each is
/// read instead of the file at its path, which needn't exist. An `.accord`
/// file or an `accord.toml` only here is one of its folder's files.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    texts: BTreeMap<PathBuf, String>,
}

impl Overlay {
    /// An overlay with no text: every file is read from disk.
    pub fn new() -> Overlay {
        Overlay::default()
    }

    /// Reads `text` as the file at `path` from now on. The path is absolute,
    /// or relative to the current folder, and its folder exists.
    pub fn insert(&mut self, path: impl Into<PathBuf>, text: impl Into<String>) {
        self.texts.insert(path.into(), text.into());
    }

    /// Reads the file inserted as `path` from disk again, and gives the text
    /// that stood in for it.
    pub fn remove(&mut self, path: &Path) -> Option<String> {
        self.texts.remove(path)
    }
}

/// A program's source, with where each of its files is.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// The program's source.
    pub sources: Sources,
    /// The path of each file a [`Diagnostic`] or a [`crate::Definition`] can
    /// name, by that name, manifests included: an overlay's own path for a
    /// file it holds. The standard library's files have none.
    pub paths: BTreeMap<String, PathBuf>,
    /// The name of the file that was asked for, as [`crate::verify_program`]
    /// takes it; `None` for a folder.
    pub target: Option<String>,
    /// Why only the file that was asked for was loaded, without the others in
    /// its folder.
    pub fallback_note: Option<String>,
}

/// What [`fast_check`] found.
#[derive(Clone, Debug)]
pub struct FastCheck {
    /// The program's source, unless it couldn't be loaded.
    pub sources: Option<Sources>,
    /// The checked program and its files' names, or why it was rejected.
    pub(crate) program: Result<(Program, Vec<String>), Diagnostic>,
    /// As [`Loaded::paths`]; when the program couldn't be loaded, the files
    /// found until then.
    pub paths: BTreeMap<String, PathBuf>,
    /// As [`Loaded::target`].
    pub target: Option<String>,
    /// As [`Loaded::fallback_note`].
    pub fallback_note: Option<String>,
}

impl FastCheck {
    /// Why the program was rejected; `None` once its names and types check.
    pub fn diagnostic(&self) -> Option<&Diagnostic> {
        self.program.as_ref().err()
    }
}

/// Reads the package in `root` and every package it imports.
pub fn load(root: &Path) -> Result<Sources, Diagnostic> {
    let overlay = Overlay::new();
    let mut loader = Loader::new(&overlay);
    loader.package(root, None)?;
    Ok(Sources {
        packages: loader.packages,
    })
}

/// Reads the program `path` belongs to, with `overlay`'s texts in place of
/// the files they stand for: a folder's, as [`load`] does, or an `.accord`
/// file's.
///
/// A file's program is its whole folder. In a folder without an
/// `accord.toml`, where two files declare the same name, the files aren't one
/// package, so the program is the file alone and the result says so in
/// `fallback_note`.
pub fn load_with_overlay(path: &Path, overlay: &Overlay) -> Result<Loaded, Diagnostic> {
    let mut loader = Loader::new(overlay);
    let (sources, target, fallback_note) = loader.program(path)?;
    Ok(Loaded {
        sources,
        paths: loader.paths,
        target,
        fallback_note,
    })
}

/// Loads the program `path` belongs to, as [`load_with_overlay`] does, and
/// checks its syntax, names and types, without a solver. Call it on a thread
/// with [`crate::STACK`].
pub fn fast_check(path: &Path, overlay: &Overlay) -> FastCheck {
    let mut loader = Loader::new(overlay);
    match loader.program(path) {
        Ok((sources, target, fallback_note)) => FastCheck {
            program: program_of(&sources),
            sources: Some(sources),
            paths: loader.paths,
            target,
            fallback_note,
        },
        Err(diagnostic) => FastCheck {
            sources: None,
            program: Err(diagnostic),
            paths: loader.paths,
            target: None,
            fallback_note: None,
        },
    }
}

/// Where a file is, however its path is written, whether or not it exists:
/// only its folder must.
fn place(path: &Path) -> PathBuf {
    if let Ok(place) = std::fs::canonicalize(path) {
        return place;
    }
    match (std::fs::canonicalize(parent(path)), path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => path.to_path_buf(),
    }
}

/// The folder a file is in.
fn parent(path: &Path) -> &Path {
    or_current(path.parent().unwrap_or(Path::new("")))
}

/// A folder's path, `.` for an empty one.
fn or_current(folder: &Path) -> &Path {
    if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    }
}

fn is_accord(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "accord")
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A canonical path as people and editors write it: without the `\\?\`
/// that Windows begins one with.
fn plain(path: PathBuf) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) else {
        return path;
    };
    match rest.strip_prefix(r"UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => PathBuf::from(rest),
    }
}

/// The files as an overlay leaves them.
struct Files<'a> {
    /// Each of the overlay's texts and paths, by where the path leads.
    open: BTreeMap<PathBuf, (&'a Path, &'a str)>,
}

impl Files<'_> {
    fn open(&self, path: &Path) -> Option<(&Path, &str)> {
        // Most loads have no overlay, and then need no path resolved.
        if self.open.is_empty() {
            return None;
        }
        self.open.get(&place(path)).copied()
    }

    fn is_file(&self, path: &Path) -> bool {
        self.open(path).is_some() || path.is_file()
    }

    fn read(&self, path: &Path) -> io::Result<String> {
        match self.open(path) {
            Some((_, text)) => Ok(text.to_string()),
            None => std::fs::read_to_string(path),
        }
    }

    /// The path to show for `name` in the folder at `place`.
    fn shown(&self, place: &Path, name: &str) -> PathBuf {
        let path = place.join(name);
        match self.open(&path) {
            Some((written, _)) => written.to_path_buf(),
            None => plain(path),
        }
    }

    /// The `.accord` files of the folder `dir`, at `place`, not its
    /// subfolders', in name order, each with its source.
    fn folder(&self, dir: &Path, place: &Path) -> io::Result<Vec<(String, String)>> {
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_file() && is_accord(&path) {
                paths.push(path);
            }
        }
        for unsaved in self.open.keys() {
            if unsaved.parent() == Some(place) && is_accord(unsaved) && !unsaved.exists() {
                paths.push(unsaved.clone());
            }
        }
        let mut files = Vec::new();
        for path in paths {
            files.push((file_name(&path), self.read(&path)?));
        }
        files.sort();
        Ok(files)
    }
}

/// The names a file declares. One that doesn't parse, as while it is being
/// written, gives those its unindented lines begin to declare.
fn declared(source: &str) -> BTreeSet<String> {
    if let Ok((program, _)) = syntax::parse_file(source, &[]) {
        let types = program.runtime_types.into_iter().map(|t| t.name);
        return types
            .chain(program.enums.into_iter().map(|e| e.name))
            .chain(program.records.into_iter().map(|r| r.name))
            .chain(program.functions.into_iter().map(|f| f.name))
            .chain(program.machines.into_iter().map(|m| m.name))
            .chain(program.capabilities.into_iter().map(|c| c.name))
            .chain(program.providers.into_iter().map(|p| p.name))
            .chain(program.bundles.into_iter().map(|b| b.name))
            .collect();
    }
    let name = |line: &str| {
        let mut words = line
            .split_whitespace()
            .skip_while(|w| matches!(*w, "pub" | "spec" | "runtime"));
        matches!(
            words.next()?,
            "fn" | "type" | "enum" | "record" | "machine" | "capability" | "provider" | "bundle"
        )
        .then_some(())?;
        let name = words
            .next()?
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next()?;
        (!name.is_empty()).then(|| name.to_string())
    };
    source
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(name)
        .collect()
}

/// A name two of `files` declare, with those files' names.
fn shared_name(files: &[(String, String)]) -> Option<(String, &str, &str)> {
    let mut owners: BTreeMap<String, &str> = BTreeMap::new();
    for (file, source) in files {
        for name in declared(source) {
            if let Some(first) = owners.get(&name) {
                return Some((name, first, file));
            }
            owners.insert(name, file);
        }
    }
    None
}

struct Loader<'a> {
    files: Files<'a>,
    packages: Vec<Package>,
    /// As [`Loaded::paths`].
    paths: BTreeMap<String, PathBuf>,
    /// Each loaded package's folder, as `packages` holds them.
    places: Vec<PathBuf>,
    /// The packages being loaded, each importing the next.
    importing: Vec<(String, PathBuf)>,
}

impl<'a> Loader<'a> {
    fn new(overlay: &'a Overlay) -> Loader<'a> {
        Loader {
            files: Files {
                open: overlay
                    .texts
                    .iter()
                    .map(|(path, text)| (place(path), (path.as_path(), text.as_str())))
                    .collect(),
            },
            packages: Vec::new(),
            paths: BTreeMap::new(),
            places: Vec::new(),
            importing: Vec::new(),
        }
    }

    /// The program `path` belongs to, the name of the file it is, and why
    /// that file was loaded alone, if it was.
    fn program(
        &mut self,
        path: &Path,
    ) -> Result<(Sources, Option<String>, Option<String>), Diagnostic> {
        if path.is_dir() {
            self.package(path, None)?;
            let packages = std::mem::take(&mut self.packages);
            return Ok((Sources { packages }, None, None));
        }
        let missing = |kind: io::ErrorKind| unavailable(path, &kind.into());
        if !is_accord(path) {
            return Err(missing(io::ErrorKind::InvalidInput));
        }
        if !self.files.is_file(path) {
            return Err(missing(io::ErrorKind::NotFound));
        }
        let dir = parent(path);
        self.package(dir, None)?;
        let mut packages = std::mem::take(&mut self.packages);
        let root = &mut packages[0];
        // The path can spell the name another way than its folder does.
        let own = file_name(path);
        let at = root
            .files
            .iter()
            .position(|(name, _)| *name == own)
            .or_else(|| {
                let sought = place(path);
                let same = |(name, _): &(String, String)| place(&dir.join(name)) == sought;
                root.files.iter().position(same)
            })
            .ok_or_else(|| missing(io::ErrorKind::NotFound))?;
        let target = root.files[at].0.clone();
        let mut note = None;
        // Only a package without an `accord.toml` has no name.
        if root.name.is_empty()
            && let Some((name, first, second)) = shared_name(&root.files)
        {
            note = Some(format!(
                "`{target}` is checked on its own, without the other files in its folder: `{first}` and `{second}` both declare `{name}`, and the folder has no `{MANIFEST}`"
            ));
            root.files = vec![root.files.swap_remove(at)];
            self.paths.retain(|name, _| *name == target);
        }
        Ok((Sources { packages }, Some(target), note))
    }

    /// Loads the package in `dir`: the root, or a dependency with the name
    /// it is listed under and the manifest that lists it, where a problem
    /// with the listing is reported.
    fn package(&mut self, dir: &Path, listed: Option<(&str, &str)>) -> Result<(), Diagnostic> {
        let unreadable = |error: io::Error| match listed {
            Some((name, by)) => unavailable_dependency(name, by, &error),
            None => unavailable(dir, &error),
        };
        let place = std::fs::canonicalize(dir).map_err(unreadable)?;
        let own = listed.map_or(MANIFEST.to_string(), |(name, _)| {
            format!("{name}/{MANIFEST}")
        });
        let manifest_path = dir.join(MANIFEST);
        let manifest = if self.files.is_file(&manifest_path) {
            self.paths
                .insert(own.clone(), self.files.shown(&place, MANIFEST));
            let text = self.files.read(&manifest_path).map_err(unreadable)?;
            Some(manifest(&text).map_err(|d| d.in_file(&own))?)
        } else {
            None
        };
        if let Some((expected, by)) = listed {
            match &manifest {
                None => {
                    return Err(rejected(
                        by,
                        format!("`{expected}`'s folder has no `{MANIFEST}` that names it"),
                    ));
                }
                Some(m) if m.name != expected => {
                    return Err(rejected(
                        by,
                        format!(
                            "`{expected}`'s folder holds the package `{}`, which must be listed as `{}`",
                            m.name, m.name
                        ),
                    ));
                }
                Some(_) => {}
            }
        }
        let (name, dependencies) =
            manifest.map_or((String::new(), Vec::new()), |m| (m.name, m.dependencies));
        let by = listed.map_or(MANIFEST, |(_, by)| by);
        if let Some(start) = self.importing.iter().position(|(_, p)| *p == place) {
            let cycle: Vec<&str> = self.importing[start..]
                .iter()
                .map(|(n, _)| n.as_str())
                .chain([name.as_str()])
                .collect();
            return Err(rejected(
                by,
                format!("packages import each other: {}", cycle.join(" imports ")),
            ));
        }
        if let Some(index) = self.packages.iter().position(|p| p.name == name) {
            if self.places[index] == place {
                return Ok(());
            }
            return Err(rejected(
                by,
                format!("two folders hold a package named `{name}`"),
            ));
        }
        let files = self.files.folder(dir, &place).map_err(unreadable)?;
        for (file, _) in &files {
            let named = listed.map_or(file.clone(), |(name, _)| format!("{name}/{file}"));
            self.paths.insert(named, self.files.shown(&place, file));
        }
        self.packages.push(Package {
            name: name.clone(),
            dependencies: dependencies.iter().map(|(n, _)| n.clone()).collect(),
            files,
        });
        self.places.push(place.clone());
        self.importing.push((name, place));
        for (dependency, path) in &dependencies {
            exact_case(dir, path)
                .map_err(|e| unavailable_dependency(dependency, &own, &e))?
                .map_err(|why| rejected(&own, format!("`dependencies.{dependency}`: {why}")))?;
            self.package(&dir.join(path), Some((dependency, &own)))?;
        }
        self.importing.pop();
        Ok(())
    }
}

fn unavailable(dir: &Path, error: &io::Error) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::InputUnavailable,
        file: None,
        line: 0,
        message: format!("{}: {error}", dir.display()),
    }
}

/// A dependency's folder that couldn't be read, reported in the manifest that
/// lists it.
fn unavailable_dependency(name: &str, by: &str, error: &io::Error) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::InputUnavailable,
        file: Some(by.to_string()),
        line: 0,
        message: format!("the folder of the dependency `{name}` can't be read: {error}"),
    }
}

/// Why a dependency's `path` doesn't read the same on every system; None when
/// it does, as far as its text tells.
fn not_portable(path: &str) -> Option<&'static str> {
    let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if path.contains('\\') {
        Some("has a backslash: separate folders with `/`")
    } else if path.starts_with('/') || drive || Path::new(path).is_absolute() {
        Some("isn't relative: write it from the folder of this `accord.toml`")
    } else {
        None
    }
}

/// Whether each folder a dependency's `path` names from `dir` is spelled as
/// on disk, even where the file system ignores case; the inner error says
/// which isn't. A folder that doesn't exist is left for its load to report.
fn exact_case(dir: &Path, path: &str) -> io::Result<Result<(), String>> {
    let mut at = dir.to_path_buf();
    for part in path.split('/').filter(|part| !matches!(*part, "" | ".")) {
        let next = at.join(part);
        if part != ".." && next.exists() {
            let (mut exact, mut similar) = (false, None);
            for entry in std::fs::read_dir(or_current(&at))? {
                let name = entry?.file_name().to_string_lossy().into_owned();
                exact |= name == part;
                if name.to_lowercase() == part.to_lowercase() {
                    similar = Some(name);
                }
            }
            if !exact {
                let actual = similar.map_or(String::new(), |name| format!(": it is `{name}`"));
                return Ok(Err(format!(
                    "`{path}` doesn't spell the folder `{part}` as it is on disk{actual}"
                )));
            }
        }
        at = next;
    }
    Ok(Ok(()))
}

fn rejected(file: &str, message: String) -> Diagnostic {
    Diagnostic::new(0, message).in_file(file)
}

/// Reads an `accord.toml`: `[package]` with its `name`, and `[dependencies]`,
/// each `name = { path = "folder" }` with a path that reads the same on every
/// system. Anything else is an error.
fn manifest(text: &str) -> Result<Manifest, Diagnostic> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e
            .span()
            .map_or(0, |span| text[..span.start].matches('\n').count() + 1);
        Diagnostic::new(line, e.message().trim().to_string())
    })?;
    let fail = |message: String| Err(Diagnostic::new(0, message));
    if let Some(key) = table
        .keys()
        .find(|k| *k != "package" && *k != "dependencies")
    {
        return fail(format!("`{key}` isn't a table an `{MANIFEST}` has"));
    }
    let Some(package) = table.get("package").and_then(toml::Value::as_table) else {
        return fail(format!("an `{MANIFEST}` needs `[package]` with its `name`"));
    };
    if let Some(key) = package.keys().find(|k| *k != "name") {
        return fail(format!("`package.{key}` isn't a field an `{MANIFEST}` has"));
    }
    let Some(name) = package.get("name").and_then(toml::Value::as_str) else {
        return fail("`package.name` must be a text".to_string());
    };
    valid_name(name)?;
    let mut dependencies = Vec::new();
    if let Some(listed) = table.get("dependencies") {
        let Some(listed) = listed.as_table() else {
            return fail("`dependencies` must be a table".to_string());
        };
        for (dependency, entry) in listed {
            valid_name(dependency)?;
            let path = entry.as_table().and_then(|entry| {
                let only_path = entry.keys().all(|k| k == "path");
                entry
                    .get("path")
                    .and_then(toml::Value::as_str)
                    .filter(|_| only_path)
            });
            let Some(path) = path else {
                return fail(format!(
                    "`dependencies.{dependency}` must be `{{ path = \"folder\" }}`"
                ));
            };
            if let Some(why) = not_portable(path) {
                return fail(format!("`dependencies.{dependency}`: `{path}` {why}"));
            }
            dependencies.push((dependency.clone(), path.to_string()));
        }
    }
    Ok(Manifest {
        name: name.to_string(),
        dependencies,
    })
}

/// Why no package can be named `std`.
fn standard_name_taken() -> String {
    format!(
        "`{STANDARD}` can't name a package: it is the standard library's, which ships with Accord and is imported without listing it"
    )
}

/// A package's name: lowercase letters, digits and `_`, starting with a
/// letter, not a keyword, and not the standard library's.
fn valid_name(name: &str) -> Result<(), Diagnostic> {
    let well_formed = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if name == STANDARD {
        Err(Diagnostic::new(0, standard_name_taken()))
    } else if well_formed && !syntax::is_keyword(name) {
        Ok(())
    } else {
        Err(Diagnostic::new(
            0,
            format!(
                "`{name}` can't name a package: a package's name is lowercase letters, digits and `_`, and not a keyword"
            ),
        ))
    }
}

/// A program's packages parsed into one program and checked, with each
/// file's name: a root file's own, an imported package's after its package,
/// as `review/review.accord`.
pub(crate) fn program_of(sources: &Sources) -> Result<(Program, Vec<String>), Diagnostic> {
    let mut names = Vec::new();
    let mut parsed = Vec::new();
    let mut reach = Vec::new();
    if sources.packages.iter().any(|p| p.name == STANDARD) {
        return Err(Diagnostic::new(0, standard_name_taken()));
    }
    let standard = standard();
    // The program's packages, then the standard library once a file
    // imports it.
    let mut packages: Vec<&Package> = sources.packages.iter().collect();
    let mut index = 0;
    while let Some(&package) = packages.get(index) {
        let mut part = empty();
        let mut uses = package.dependencies.clone();
        for (name, source) in &package.files {
            let file = if index == 0 {
                name.clone()
            } else {
                format!("{}/{name}", package.name)
            };
            let (mut declared, imports) =
                syntax::parse_file(source, &package.dependencies).map_err(|d| d.in_file(&file))?;
            if imports.iter().any(|(import, _)| import == STANDARD) {
                if !packages.iter().any(|p| p.name == STANDARD) {
                    packages.push(&standard);
                }
                if !uses.iter().any(|u| u == STANDARD) {
                    uses.push(STANDARD.to_string());
                }
            }
            if let Some((import, line)) = imports
                .iter()
                .find(|(import, _)| import != STANDARD && !package.dependencies.contains(import))
            {
                return Err(Diagnostic::new(
                    *line,
                    format!(
                        "`{import}` isn't among the dependencies in its package's `{MANIFEST}`"
                    ),
                )
                .in_file(&file));
            }
            let runtime = declared
                .runtime_types
                .iter()
                .map(|t| t.line)
                .chain(
                    declared
                        .functions
                        .iter()
                        .filter(|f| f.is_runtime())
                        .map(|f| f.line),
                )
                .min();
            if let (true, Some(line)) = (index > 0, runtime) {
                return Err(Diagnostic::new(
                    line,
                    "a runtime declaration belongs to the program's root package, not to a package it imports",
                )
                .in_file(&file));
            }
            if let (true, Some(bind)) = (index > 0, declared.binds.first()) {
                return Err(Diagnostic::new(
                    bind.line,
                    "only the program's root package binds `main`: a package it imports declares capabilities, providers and bundles",
                )
                .in_file(&file));
            }
            set_file(&mut declared, names.len());
            names.push(file);
            append(&mut part, declared);
        }
        reach.push(Reach {
            package: if index == 0 {
                String::new()
            } else {
                package.name.clone()
            },
            uses,
        });
        parsed.push(part);
        index += 1;
    }
    let publics: Vec<Vec<String>> = parsed.iter().map(publics).collect();
    for part in &mut parsed {
        reachable(part, &packages, &publics).map_err(|(d, file)| d.in_file(&names[file]))?;
        public_types(part).map_err(|(d, file)| d.in_file(&names[file]))?;
    }
    let mut program = empty();
    for (index, mut part) in parsed.into_iter().enumerate() {
        if index > 0 {
            qualify(&mut part, &packages[index].name);
        }
        append(&mut program, part);
    }
    check_packages(&mut program, &names, &reach)?;
    Ok((program, names))
}

fn empty() -> Program {
    Program::default()
}

fn set_file(program: &mut Program, file: usize) {
    program.runtime_types.iter_mut().for_each(|t| t.file = file);
    program.enums.iter_mut().for_each(|e| e.file = file);
    program.records.iter_mut().for_each(|r| r.file = file);
    program.functions.iter_mut().for_each(|f| f.file = file);
    for machine in &mut program.machines {
        machine.file = file;
        machine
            .inits
            .iter_mut()
            .chain(&mut machine.events)
            .chain(&mut machine.observers)
            .for_each(|f| f.file = file);
    }
    program.examples.iter_mut().for_each(|e| e.file = file);
    program
        .machine_examples
        .iter_mut()
        .for_each(|e| e.file = file);
    for capability in &mut program.capabilities {
        capability.file = file;
        capability.operations.iter_mut().for_each(|o| o.file = file);
    }
    for provider in &mut program.providers {
        provider.file = file;
        provider.operations.iter_mut().for_each(|o| o.file = file);
    }
    program.bundles.iter_mut().for_each(|b| b.file = file);
    program.binds.iter_mut().for_each(|b| b.file = file);
}

fn append(program: &mut Program, part: Program) {
    program.runtime_types.extend(part.runtime_types);
    program.enums.extend(part.enums);
    program.records.extend(part.records);
    program.functions.extend(part.functions);
    program.machines.extend(part.machines);
    program.examples.extend(part.examples);
    program.machine_examples.extend(part.machine_examples);
    program.capabilities.extend(part.capabilities);
    program.providers.extend(part.providers);
    program.bundles.extend(part.bundles);
    program.binds.extend(part.binds);
}

/// The names a package's `pub` declarations have.
fn publics(program: &Program) -> Vec<String> {
    let functions = program
        .functions
        .iter()
        .filter(|f| f.public)
        .map(|f| &f.name);
    let enums = program.enums.iter().filter(|e| e.public).map(|e| &e.name);
    let records = program.records.iter().filter(|r| r.public).map(|r| &r.name);
    let machines = program
        .machines
        .iter()
        .filter(|m| m.public)
        .map(|m| &m.name);
    let capabilities = program.capabilities.iter().filter(|c| c.public);
    let providers = program.providers.iter().filter(|p| p.public);
    let bundles = program.bundles.iter().filter(|b| b.public);
    functions
        .chain(enums)
        .chain(records)
        .chain(machines)
        .chain(capabilities.map(|c| &c.name))
        .chain(providers.map(|p| &p.name))
        .chain(bundles.map(|b| &b.name))
        .cloned()
        .collect()
}

/// How a name is used where [`names`] finds it.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// It names a declaration of the program: a function, enum, record,
    /// machine, runtime type, capability, provider or bundle.
    Declaration,
    /// It refers to a declaration: a type, a call, a variant's enum, a
    /// record's value, an example's function or machine, a capability listed
    /// or needed, a provider or bundle bound.
    Reference,
    /// A name an expression reads: a parameter, a binding, or a bare variant.
    Value,
}

/// A rejection, with the index of the file it is in.
type Rejected = (Diagnostic, usize);

/// What [`names`] calls with each name: the name, how it is used, and the
/// index of its file and its line.
type Visit<'a> = dyn FnMut(&mut String, Use, usize, usize) -> Result<(), Rejected> + 'a;

/// Each name a package's declarations hold, with how it is used, its file
/// and its line, for `visit` to read or change.
fn names(program: &mut Program, visit: &mut Visit) -> Result<(), Rejected> {
    for t in &mut program.runtime_types {
        visit(&mut t.name, Use::Declaration, t.file, t.line)?;
    }
    for e in &mut program.enums {
        visit(&mut e.name, Use::Declaration, e.file, e.line)?;
        for (_, ty) in e.fields.iter_mut().flatten() {
            type_names(ty, &mut |n| visit(n, Use::Reference, e.file, e.line))?;
        }
    }
    for r in &mut program.records {
        visit(&mut r.name, Use::Declaration, r.file, r.line)?;
        for (_, ty) in &mut r.fields {
            type_names(ty, &mut |n| visit(n, Use::Reference, r.file, r.line))?;
        }
    }
    for f in &mut program.functions {
        visit(&mut f.name, Use::Declaration, f.file, f.line)?;
        let file = f.file;
        function_names(f, file, visit)?;
    }
    for m in &mut program.machines {
        visit(&mut m.name, Use::Declaration, m.file, m.line)?;
        for (_, ty) in &mut m.state {
            type_names(ty, &mut |n| visit(n, Use::Reference, m.file, m.line))?;
        }
        let file = m.file;
        for member in m
            .inits
            .iter_mut()
            .chain(&mut m.events)
            .chain(&mut m.observers)
        {
            function_names(member, file, visit)?;
        }
        for clause in &mut m.invariants {
            expr_names(&mut clause.expr, file, visit)?;
        }
    }
    for e in &mut program.examples {
        visit(&mut e.function, Use::Reference, e.file, e.line)?;
        for (_, arg) in &mut e.args {
            expr_names(arg, e.file, visit)?;
        }
        expr_names(&mut e.expected, e.file, visit)?;
        if let Some(with) = &mut e.with {
            with_names(with, e.file, visit)?;
        }
    }
    for e in &mut program.machine_examples {
        visit(&mut e.machine, Use::Reference, e.file, e.line)?;
        for step in &mut e.steps {
            expr_names(step, e.file, visit)?;
        }
        expr_names(&mut e.gives, e.file, visit)?;
    }
    for c in &mut program.capabilities {
        visit(&mut c.name, Use::Declaration, c.file, c.line)?;
        for operation in &mut c.operations {
            function_names(operation, c.file, visit)?;
        }
    }
    for p in &mut program.providers {
        let (file, line) = (p.file, p.line);
        visit(&mut p.name, Use::Declaration, file, line)?;
        visit(&mut p.capability, Use::Reference, file, line)?;
        for need in &mut p.needs {
            visit(need, Use::Reference, file, line)?;
        }
        if let Some((_, ty)) = &mut p.state {
            type_names(ty, &mut |n| visit(n, Use::Reference, file, line))?;
        }
        for operation in &mut p.operations {
            function_names(operation, file, visit)?;
        }
    }
    for b in &mut program.bundles {
        visit(&mut b.name, Use::Declaration, b.file, b.line)?;
        binding_names(&mut b.bindings, b.file, visit)?;
    }
    for b in &mut program.binds {
        visit(&mut b.function, Use::Reference, b.file, b.line)?;
        with_names(&mut b.with, b.file, visit)?;
    }
    Ok(())
}

fn with_names(with: &mut With, file: usize, visit: &mut Visit) -> Result<(), Rejected> {
    for bundle in &mut with.bundles {
        visit(bundle, Use::Reference, file, with.line)?;
    }
    binding_names(&mut with.bindings, file, visit)
}

fn binding_names(
    bindings: &mut [ProviderBinding],
    file: usize,
    visit: &mut Visit,
) -> Result<(), Rejected> {
    for binding in bindings {
        visit(&mut binding.capability, Use::Reference, file, binding.line)?;
        visit(&mut binding.provider, Use::Reference, file, binding.line)?;
        if let Some(state) = &mut binding.state {
            expr_names(state, file, visit)?;
        }
    }
    Ok(())
}

/// The names a function's signature, clauses and body hold, but not its own;
/// `file` is the file it is declared in.
fn function_names(f: &mut Function, file: usize, visit: &mut Visit) -> Result<(), Rejected> {
    let line = f.line;
    for (_, ty) in &mut f.params {
        type_names(ty, &mut |n| visit(n, Use::Reference, file, line))?;
    }
    type_names(&mut f.ret, &mut |n| visit(n, Use::Reference, file, line))?;
    for capability in &mut f.capabilities {
        visit(capability, Use::Reference, file, line)?;
    }
    for clause in &mut f.clauses {
        expr_names(&mut clause.expr, file, visit)?;
    }
    match &mut f.body {
        Body::Expr(body) => expr_names(body, file, visit)?,
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &mut row.condition {
                    expr_names(condition, file, visit)?;
                }
                expr_names(&mut row.result, file, visit)?;
            }
        }
        Body::Runtime | Body::Fold(_) => {}
    }
    Ok(())
}

fn type_names(
    ty: &mut Type,
    visit: &mut dyn FnMut(&mut String) -> Result<(), Rejected>,
) -> Result<(), Rejected> {
    match ty {
        Type::Apply(name, args) => {
            visit(name)?;
            for arg in args {
                type_names(arg, visit)?;
            }
            Ok(())
        }
        Type::Parameter(_) => Ok(()),
        Type::Enum(name) | Type::Record(name) | Type::Runtime(name) => visit(name),
        Type::List(inner) | Type::Set(inner) => type_names(inner, visit),
        Type::Map(key, value) => {
            type_names(key, visit)?;
            type_names(value, visit)
        }
        Type::Bool | Type::Int(_) | Type::Rat | Type::Text | Type::Bytes => Ok(()),
    }
}

fn expr_names(expr: &mut Expr, file: usize, visit: &mut Visit) -> Result<(), Rejected> {
    let line = expr.line();
    match expr {
        Expr::Name(name, _) => visit(name, Use::Value, file, line)?,
        Expr::Call(name, ..)
        | Expr::Record(name, ..)
        | Expr::Variant(name, ..)
        | Expr::Construct(name, ..) => visit(name, Use::Reference, file, line)?,
        Expr::Fold(fold) => match &mut fold.start {
            Start::Machine { machine, .. } => visit(machine, Use::Reference, file, line)?,
            Start::State { step, .. } => visit(step, Use::Reference, file, line)?,
        },
        _ => {}
    }
    for child in expr.children_mut() {
        expr_names(child, file, visit)?;
    }
    Ok(())
}

/// Checks that each `package.name` a package's files write names a `pub`
/// declaration of that package, and that no declaration is named so.
fn reachable(
    program: &mut Program,
    packages: &[&Package],
    publics: &[Vec<String>],
) -> Result<(), Rejected> {
    names(program, &mut |name, used, file, line| {
        let Some((head, rest)) = name.split_once('.') else {
            return Ok(());
        };
        let Some(index) = packages.iter().position(|p| p.name == head) else {
            return Ok(());
        };
        let member = rest.split('.').next().unwrap_or(rest);
        let rejected = |message: String| Err((Diagnostic::new(line, message), file));
        if used == Use::Declaration {
            return rejected(format!(
                "`{name}` can't name a declaration: `{head}` is an imported package"
            ));
        }
        if !publics[index].iter().any(|p| p == member) {
            return rejected(format!(
                "`{head}` has no `pub` declaration `{member}`: only a `pub` declaration is reached from another package"
            ));
        }
        Ok(())
    })
}

/// Checks that a package's `pub` declarations name only types other
/// packages can name too: a `pub` function's parameters and result, a `pub`
/// record's fields, a `pub` enum's variants' fields, a `pub` machine's state
/// and a `pub` capability's operations. What a `pub` function, provider or
/// bundle lists, provides, needs or binds must be `pub` too. A runtime type is the runtime's, never `pub`, and only the root
/// package declares one.
pub(crate) fn public_types(program: &Program) -> Result<(), Rejected> {
    let private: Vec<&str> = program
        .enums
        .iter()
        .filter(|e| !e.public)
        .map(|e| e.name.as_str())
        .chain(
            program
                .records
                .iter()
                .filter(|r| !r.public)
                .map(|r| r.name.as_str()),
        )
        .collect();
    let hides = |owner: &str, hidden: &str| {
        format!(
            "`{owner}` is `pub` but names `{hidden}`, which isn't: make `{hidden}` `pub`, or `{owner}` not"
        )
    };
    let check = |owner: &str, ty: &Type, file: usize, line: usize| {
        let mut found = None;
        let mut ty = ty.clone();
        let _ = type_names(&mut ty, &mut |n| {
            if found.is_none() && private.contains(&n.as_str()) {
                found = Some(n.clone());
            }
            Ok(())
        });
        match found {
            Some(hidden) => Err((Diagnostic::new(line, hides(owner, &hidden)), file)),
            None => Ok(()),
        }
    };
    for f in program.functions.iter().filter(|f| f.public) {
        for (_, ty) in f
            .params
            .iter()
            .chain([(String::new(), f.ret.clone())].iter())
        {
            check(&f.name, ty, f.file, f.line)?;
        }
    }
    for r in program.records.iter().filter(|r| r.public) {
        for (_, ty) in &r.fields {
            check(&r.name, ty, r.file, r.line)?;
        }
    }
    for e in program.enums.iter().filter(|e| e.public) {
        for (_, ty) in e.fields.iter().flatten() {
            check(&e.name, ty, e.file, e.line)?;
        }
    }
    for m in program.machines.iter().filter(|m| m.public) {
        for (_, ty) in &m.state {
            check(&m.name, ty, m.file, m.line)?;
        }
    }
    let unlisted: Vec<&str> = program
        .capabilities
        .iter()
        .filter(|c| !c.public)
        .map(|c| c.name.as_str())
        .chain(
            program
                .providers
                .iter()
                .filter(|p| !p.public)
                .map(|p| p.name.as_str()),
        )
        .collect();
    let named = |owner: &str, name: &String, file: usize, line: usize| {
        if unlisted.contains(&name.as_str()) {
            Err((Diagnostic::new(line, hides(owner, name)), file))
        } else {
            Ok(())
        }
    };
    for f in program.functions.iter().filter(|f| f.public) {
        for capability in &f.capabilities {
            named(&f.name, capability, f.file, f.line)?;
        }
    }
    for c in program.capabilities.iter().filter(|c| c.public) {
        for o in &c.operations {
            for (_, ty) in &o.params {
                check(&c.name, ty, c.file, o.line)?;
            }
            check(&c.name, &o.ret, c.file, o.line)?;
        }
    }
    for p in program.providers.iter().filter(|p| p.public) {
        for name in p.needs.iter().chain([&p.capability]) {
            named(&p.name, name, p.file, p.line)?;
        }
        if let Some((_, ty)) = &p.state {
            check(&p.name, ty, p.file, p.line)?;
        }
    }
    for b in program.bundles.iter().filter(|b| b.public) {
        for binding in &b.bindings {
            named(&b.name, &binding.capability, b.file, binding.line)?;
            named(&b.name, &binding.provider, b.file, binding.line)?;
        }
    }
    Ok(())
}

/// Names each of an imported package's declarations after the package, as
/// `review.name`, where it is declared and wherever the package refers to it.
fn qualify(program: &mut Program, package: &str) {
    let own: Vec<String> = program
        .runtime_types
        .iter()
        .map(|t| &t.name)
        .chain(program.enums.iter().map(|e| &e.name))
        .chain(program.records.iter().map(|r| &r.name))
        .chain(program.functions.iter().map(|f| &f.name))
        .chain(program.machines.iter().map(|m| &m.name))
        .chain(program.capabilities.iter().map(|c| &c.name))
        .chain(program.providers.iter().map(|p| &p.name))
        .chain(program.bundles.iter().map(|b| &b.name))
        .cloned()
        .collect();
    let qualified = names(program, &mut |name, used, _, _| {
        let head = name.split('.').next().unwrap_or(name);
        if used != Use::Value && own.iter().any(|o| o == head) {
            *name = format!("{package}.{name}");
        }
        Ok(())
    });
    qualified.expect("qualifying rejects nothing");
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{
        FastCheck, MANIFEST, Overlay, Package, fast_check, load, load_with_overlay, plain,
    };
    use crate::DiagnosticCode;
    use std::path::{Path, PathBuf};

    /// A folder of its own, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str, files: &[(&str, &str)]) -> Folder {
            let root =
                std::env::temp_dir().join(format!("accord-overlay-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let root = plain(root.canonicalize().unwrap());
            for (name, text) in files {
                let path = root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Folder(root)
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        fn check(&self, name: &str, open: &[(&str, &str)]) -> FastCheck {
            fast_check(&self.at(name), &self.overlay(open))
        }

        fn overlay(&self, open: &[(&str, &str)]) -> Overlay {
            let mut overlay = Overlay::new();
            for (name, text) in open {
                overlay.insert(self.at(name), *text);
            }
            overlay
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The names of a program's root files.
    fn files(check: &FastCheck) -> Vec<&str> {
        check.sources.as_ref().unwrap().packages[0]
            .files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    const ONE: &str = "fn one() -> i64 { 1 }";
    const USES_ONE: &str = "fn two() -> i64 { one() }";

    #[test]
    fn an_open_buffer_is_read_instead_of_its_file() {
        let folder = Folder::new("shadow", &[("a.accord", ONE), ("b.accord", USES_ONE)]);
        assert_eq!(folder.check("b.accord", &[]).diagnostic(), None);
        let open = [("a.accord", "\nfn renamed() -> i64 { 1 }")];
        let check = folder.check("b.accord", &open);
        let diagnostic = check.diagnostic().unwrap();
        assert_eq!(diagnostic.file.as_deref(), Some("b.accord"));
        assert_eq!(check.paths["b.accord"], folder.at("b.accord"));
        // What is on disk doesn't matter, not even whether it is text.
        std::fs::write(folder.at("a.accord"), [0xff]).unwrap();
        let open = [("a.accord", ONE)];
        assert_eq!(folder.check("b.accord", &open).diagnostic(), None);
        let mut overlay = folder.overlay(&open);
        assert_eq!(overlay.remove(&folder.at("a.accord")).as_deref(), Some(ONE));
        let unreadable = load_with_overlay(&folder.at("b.accord"), &overlay).unwrap_err();
        assert_eq!(unreadable.code, DiagnosticCode::InputUnavailable);
    }

    #[test]
    fn an_unsaved_file_is_one_of_its_folders() {
        let folder = Folder::new("unsaved", &[("b.accord", USES_ONE)]);
        assert!(folder.check("b.accord", &[]).diagnostic().is_some());
        let open = [("new.accord", ONE), ("notes.txt", "not Accord")];
        for path in ["b.accord", "new.accord", ""] {
            let check = folder.check(path, &open);
            assert_eq!(check.diagnostic(), None, "{path}");
            assert_eq!(files(&check), ["b.accord", "new.accord"]);
            assert_eq!(check.paths["new.accord"], folder.at("new.accord"));
            assert_eq!(check.target.as_deref(), (!path.is_empty()).then_some(path));
        }
        // Saving the file doesn't list it twice.
        std::fs::write(folder.at("new.accord"), "stale").unwrap();
        let check = folder.check("b.accord", &open);
        assert_eq!(check.diagnostic(), None);
        assert_eq!(files(&check), ["b.accord", "new.accord"]);
        // Nothing is found where no file or buffer is.
        let missing = folder.check("missing.accord", &open);
        assert_eq!(
            missing.diagnostic().unwrap().code,
            DiagnosticCode::InputUnavailable
        );
    }

    #[test]
    fn an_open_path_is_found_however_it_is_written() {
        let folder = Folder::new("spelling", &[("a.accord", ONE), ("sub/x.txt", "")]);
        let written = folder.at("sub").join("..").join("a.accord");
        let mut overlay = Overlay::new();
        overlay.insert(&written, "fn other() -> i64 { missing }");
        let check = fast_check(&folder.at("a.accord"), &overlay);
        assert!(check.diagnostic().is_some());
        // The editor gets back the path it gave.
        assert_eq!(check.paths["a.accord"], written);
    }

    #[test]
    fn an_open_manifest_and_an_imported_buffer_are_read() {
        let folder = Folder::new(
            "manifest",
            &[
                (
                    "app/main.accord",
                    "import lib\nfn two() -> i64 { lib.one() }",
                ),
                ("lib/accord.toml", "[package]\nname = \"lib\"\n"),
                ("lib/one.accord", ONE),
            ],
        );
        assert!(folder.check("app/main.accord", &[]).diagnostic().is_some());
        let manifest = "[package]\nname = \"app\"\n[dependencies]\nlib = { path = \"../lib\" }\n";
        let public = format!("pub {ONE}");
        let open = [("app/accord.toml", manifest), ("lib/one.accord", &public)];
        let check = folder.check("app/main.accord", &open);
        assert_eq!(check.diagnostic(), None);
        for (name, path) in [
            (MANIFEST, "app/accord.toml"),
            ("main.accord", "app/main.accord"),
            ("lib/accord.toml", "lib/accord.toml"),
            ("lib/one.accord", "lib/one.accord"),
        ] {
            assert_eq!(check.paths[name], folder.at(path), "{name}");
        }
        assert_eq!(check.paths.len(), 4);
        // A rejected manifest is found too, though nothing was loaded.
        let check = folder.check("app/main.accord", &[("app/accord.toml", "[package]\n!")]);
        let diagnostic = check.diagnostic().unwrap();
        assert_eq!(
            (diagnostic.file.as_deref(), diagnostic.line),
            (Some(MANIFEST), 2)
        );
        assert_eq!(check.paths[MANIFEST], folder.at("app/accord.toml"));
        assert!(check.sources.is_none());
    }

    /// The package in `App`, whose dependency `lib`, in `Libs/lib`, is listed
    /// at `path`.
    fn importer(test: &str, path: &str) -> (Folder, FastCheck) {
        let manifest =
            format!("[package]\nname = \"app\"\n[dependencies]\nlib = {{ path = '{path}' }}\n");
        let folder = Folder::new(
            test,
            &[
                ("App/accord.toml", &manifest),
                (
                    "App/main.accord",
                    "import lib\nfn two() -> i64 { lib.one() }",
                ),
                ("Libs/lib/accord.toml", "[package]\nname = \"lib\"\n"),
                ("Libs/lib/one.accord", "pub fn one() -> i64 { 1 }"),
            ],
        );
        let check = folder.check("App", &[]);
        (folder, check)
    }

    #[test]
    fn a_dependency_path_reads_the_same_on_every_system() {
        for (index, path) in ["../Libs/lib", ".././Libs//lib/"].iter().enumerate() {
            let (_folder, check) = importer(&format!("portable-{index}"), path);
            assert_eq!(check.diagnostic(), None, "{path}");
        }
        for (index, (path, why)) in [
            ("/Libs/lib", "isn't relative"),
            ("//host/Libs/lib", "isn't relative"),
            ("C:/Libs/lib", "isn't relative"),
            ("c:Libs/lib", "isn't relative"),
            (r"..\Libs\lib", "has a backslash"),
            (r"C:\Libs\lib", "has a backslash"),
        ]
        .iter()
        .enumerate()
        {
            let (_folder, check) = importer(&format!("unportable-{index}"), path);
            let diagnostic = check.diagnostic().unwrap();
            assert_eq!(diagnostic.file.as_deref(), Some(MANIFEST));
            for part in ["`dependencies.lib`", path, why] {
                assert!(diagnostic.message.contains(part), "{}", diagnostic.message);
            }
        }
    }

    #[test]
    fn a_dependency_path_has_the_case_of_the_folders_on_disk() {
        for (index, path) in ["../libs/lib", "../Libs/LIB"].iter().enumerate() {
            let (folder, check) = importer(&format!("case-{index}"), path);
            let diagnostic = check.diagnostic().unwrap();
            assert_eq!(diagnostic.file.as_deref(), Some(MANIFEST));
            let message = &diagnostic.message;
            // Where case tells folders apart, there is no such folder.
            let expected = if folder.at("app").exists() {
                "as it is on disk: it is `"
            } else {
                "the dependency `lib` can't be read"
            };
            assert!(message.contains(expected), "{message}");
        }
    }

    #[test]
    fn a_missing_dependency_is_reported_in_the_manifest_that_lists_it() {
        let (folder, check) = importer("missing", "../nope");
        let diagnostic = check.diagnostic().unwrap();
        assert_eq!(diagnostic.code, DiagnosticCode::InputUnavailable);
        assert_eq!(diagnostic.file.as_deref(), Some(MANIFEST));
        let message = &diagnostic.message;
        assert!(message.contains("the dependency `lib`"), "{message}");
        assert_eq!(check.paths[MANIFEST], folder.at("App/accord.toml"));
        assert_eq!(load(&folder.at("App")).unwrap_err(), *diagnostic);
    }

    #[test]
    fn a_new_package_is_named_after_its_folder() {
        for (folder, name) in [
            ("app", "app"),
            ("My App-2", "my_app_2"),
            ("_x__y - z.", "x__y_z"),
        ] {
            assert_eq!(Package::name_for(folder).as_deref(), Ok(name));
        }
        for folder in ["", "...", "2nd", "std", "fn"] {
            assert!(Package::name_for(folder).is_err(), "{folder}");
        }
    }

    #[test]
    fn a_folder_that_repeats_a_name_is_not_one_package() {
        let folder = Folder::new(
            "repeats",
            &[
                ("a.accord", ONE),
                ("b.accord", "record one { n: i64 }"),
                ("c.accord", "fn three() -> i64 { 3 }"),
            ],
        );
        // Two files that repeat a name separate every file in the folder.
        for target in ["a.accord", "c.accord"] {
            let check = folder.check(target, &[]);
            assert_eq!(check.diagnostic(), None);
            assert_eq!(files(&check), [target]);
            assert_eq!(check.paths.len(), 1);
            let note = check.fallback_note.unwrap();
            for part in [target, "`a.accord`", "`b.accord`", "`one`"] {
                assert!(note.contains(part), "{note}");
            }
        }
        // A file being written keeps the names it had.
        let broken = [("a.accord", "pub fn one() -> i64 {\n    fn two(")];
        let check = folder.check("c.accord", &broken);
        assert_eq!(files(&check), ["c.accord"]);
        assert_eq!(check.diagnostic(), None);
        // A folder asked for by name is one program all the same.
        let whole = load_with_overlay(&folder.0, &Overlay::new()).unwrap();
        assert_eq!(whole.sources, load(&folder.0).unwrap());
        assert_eq!((whole.target, whole.fallback_note), (None, None));
        // So is a package, whose repeated name is an error.
        let open = [
            (MANIFEST, "[package]\nname = \"p\"\n"),
            ("b.accord", "\nfn one() -> i64 { 2 }"),
        ];
        let check = folder.check("a.accord", &open);
        let diagnostic = check.diagnostic().unwrap();
        assert_eq!(
            (diagnostic.file.as_deref(), diagnostic.line),
            (Some("b.accord"), 2)
        );
        assert_eq!(check.fallback_note, None);
    }

    #[test]
    fn a_name_repeated_in_one_file_is_an_error_not_a_reason_to_fall_back() {
        let twice = format!("{ONE}\n{ONE}");
        let folder = Folder::new("twice", &[("a.accord", &twice), ("b.accord", USES_ONE)]);
        let check = folder.check("b.accord", &[]);
        assert_eq!(check.fallback_note, None);
        let diagnostic = check.diagnostic().unwrap();
        assert_eq!(
            (diagnostic.file.as_deref(), diagnostic.line),
            (Some("a.accord"), 2)
        );
    }

    #[test]
    fn a_canonical_path_is_shown_as_it_is_written() {
        for (canonical, shown) in [
            (r"\\?\D:\a\b.accord", r"D:\a\b.accord"),
            (r"\\?\UNC\host\share\b.accord", r"\\host\share\b.accord"),
            ("/a/b.accord", "/a/b.accord"),
        ] {
            assert_eq!(plain(PathBuf::from(canonical)), Path::new(shown));
        }
    }
}
