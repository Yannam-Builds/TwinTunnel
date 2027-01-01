//! Routing by program: any program's traffic goes through the networks chosen for it, with nothing
//! to set up in the program. A virtual adapter (Wintun) catches the PC's connections; each one's
//! owner is looked up, and it leaves through its program's networks. Everything else leaves the
//! way the OS would have sent it, or, in whole-PC mode, balanced over the networks.
//!
//! The adapter's routes are more specific than any default route and are "active only", so nothing
//! about the PC's own routes changes and nothing is left behind after a crash or a restart.

#[cfg(not(target_os = "android"))]
pub mod direct;
#[cfg(not(target_os = "android"))]
mod guard;
#[cfg(not(target_os = "android"))]
mod decision;
#[cfg(not(target_os = "android"))]
pub mod owner;
#[cfg(not(target_os = "android"))]
mod packet;
#[cfg(not(target_os = "android"))]
mod stack;

#[cfg(not(target_os = "android"))]
pub use stack::{Router, RuleStats};
#[cfg(not(target_os = "android"))]
pub(crate) use guard::protection;

use serde::{Deserialize, Serialize};
use std::path::{Component, Path};
use std::sync::Arc;

pub const ADAPTER: &str = "TwinTunnel";
pub const MAX_APPS: usize = 100;

/// What the latest firewall transaction established, separate from router liveness.
#[cfg(not(target_os = "android"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Protection {
    Disabled,
    Requested,
    Protected,
    Unavailable,
    BestEffort,
    Fallback,
}

/// Protect strict programs before any routes are installed.
#[cfg(not(target_os = "android"))]
pub(crate) fn lock_strict(rules: &[AppRule]) {
    guard::set(0, rules);
}

/// Frees every program held to its networks (see guard.rs).
#[cfg(not(target_os = "android"))]
pub fn unlock() {
    guard::set(0, &[]);
}

fn yes() -> bool {
    true
}

/// "This program goes through these networks."
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// The selected executable or folder.
    pub path: String,
    #[serde(default)]
    pub folder: bool,
    /// Network ids; its connections are spread over the ones that are up.
    pub networks: Vec<String>,
    /// When none of them can carry it: true = as if there were no rule, false = blocked.
    #[serde(default)]
    pub fallback: bool,
    /// Legacy setting, read only to explain ignored parent rules in routing diagnostics.
    #[serde(default)]
    pub children: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// Checks a rule before it's saved, and fills in what's left to us.
pub fn check(r: &mut AppRule, others: &[AppRule], links: &[String]) -> anyhow::Result<()> {
    use anyhow::{bail, ensure};
    r.path = r.path.trim().trim_matches('"').to_string();
    r.name = r.name.trim().chars().take(60).collect();
    let file = Path::new(&r.path);
    ensure!(!r.path.is_empty() && (file.is_absolute() || !cfg!(windows)), "Choose the program's file");
    if r.folder {
        ensure!(folder_root(&r.path).is_some(), "Choose an existing local folder. Drive roots and linked folders aren’t supported");
    } else {
        ensure!(!cfg!(windows) || r.path.to_lowercase().ends_with(".exe"), "Choose a program (.exe). For a shortcut, pick the program it starts");
    }
    if std::env::current_exe().is_ok_and(|me| {
        let own = normal(&me.to_string_lossy());
        let selected = normal(&r.path);
        if r.folder { inside(&own, &selected) } else { own == selected }
    }) {
        bail!("TwinTunnel's own traffic already uses your networks");
    }
    if r.name.is_empty() {
        let name = if r.folder { file.file_name() } else { file.file_stem() };
        r.name = name.map(|n| n.to_string_lossy().into()).unwrap_or_else(|| r.path.clone());
    }
    r.networks.retain(|n| links.contains(n));
    r.networks.dedup();
    ensure!(!r.networks.is_empty(), "Choose at least one network");
    if let Some(o) = others.iter().find(|o| o.id != r.id && o.folder == r.folder && Path::new(&normal(&o.path)) == Path::new(&normal(&r.path))) {
        bail!("{} already has networks chosen. Edit that one instead", o.name);
    }
    if r.id.is_empty() {
        ensure!(others.len() < MAX_APPS, "That's the most programs there can be ({MAX_APPS})");
        r.id = uuid::Uuid::new_v4().to_string();
    } else {
        ensure!(others.iter().any(|o| o.id == r.id), "That program was removed");
    }
    Ok(())
}

/// Compare complete executable paths without widening a selection to other versions.
pub fn normal(path: &str) -> String {
    #[cfg(windows)]
    {
        let path = path.replace('/', "\\");
        let path = path.strip_prefix(r"\\?\").filter(|p| p.as_bytes().get(1..3) == Some(b":\\")).unwrap_or(&path);
        path.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
    }
}

fn inside(image: &str, folder: &str) -> bool {
    let path = Path::new(image);
    let root = Path::new(folder);
    path != root && path.starts_with(root)
}

fn local_path(path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
        let drive = match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
            _ => return false,
        };
        let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: a NUL-terminated root name; the system only queries the drive's type.
        return matches!(unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6);
    }
    #[cfg(not(windows))]
    true
}

fn safe_tree(path: &Path) -> bool {
    if !local_path(path) {
        return false;
    }
    // Check each component before using it as an ancestor. A selected folder never follows
    // reparse points, including links or mounted paths that could lead to a network share.
    let mut at = std::path::PathBuf::new();
    for component in path.components() {
        at.push(component);
        if matches!(component, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&at) else { return false };
        if meta.file_type().is_symlink() {
            return false;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
    }
    true
}

pub(super) fn folder_root(path: &str) -> Option<String> {
    let chosen = normal(path);
    let chosen = Path::new(&chosen);
    if chosen.parent().is_none() || chosen.file_name().is_none() || !safe_tree(chosen) || !chosen.is_dir() {
        return None;
    }
    let real = chosen.canonicalize().ok()?;
    let real = normal(real.to_str()?);
    // A junction or symlink must not silently redirect a saved rule to another directory.
    (chosen == Path::new(&real)).then_some(real)
}

#[derive(Clone)]
pub(super) struct Image {
    /// Path as reported by the owning process.
    pub path: String,
    key: String,
    /// Resolved path, present when the image could be inside an explicitly selected folder.
    pub resolved: Option<String>,
}

impl Image {
    fn exact(path: &str) -> Self {
        Self { path: path.to_owned(), key: normal(path), resolved: None }
    }
}

/// What to do with a program's traffic.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Verdict {
    /// The way the OS would have sent it.
    Direct,
    /// Balanced over the networks (whole-PC mode).
    Auto,
    Rule { id: String, networks: Arc<Vec<String>>, fallback: bool, folder: bool },
}

impl Verdict {
    pub fn unruled(whole: bool) -> Self {
        if whole { Self::Auto } else { Self::Direct }
    }
}

/// Enabled rules, with executable rules ahead of folders and deepest folders first.
#[derive(Clone, Default)]
pub(crate) struct Table {
    exact: Vec<(String, AppRule)>,
    folders: Vec<(String, AppRule)>,
}

impl Table {
    pub fn new(rules: &[AppRule]) -> Table {
        let mut table = Table::default();
        let own = std::env::current_exe().ok().map(|p| normal(&p.to_string_lossy()));
        for rule in rules.iter().filter(|r| r.enabled) {
            if !rule.folder {
                table.exact.push((normal(&rule.path), rule.clone()));
            } else if let Some(root) = folder_root(&rule.path).filter(|root| own.as_ref().is_none_or(|own| !inside(own, root))) {
                table.folders.push((root, rule.clone()));
            }
        }
        table.folders.sort_by_key(|(root, _)| std::cmp::Reverse(Path::new(root).components().count()));
        table
    }

    pub fn has_legacy_parent_rules(&self) -> bool {
        self.exact.iter().any(|(_, r)| r.children)
    }

    pub fn has_strict_folders(&self) -> bool {
        self.folders.iter().any(|(_, r)| !r.fallback)
    }

    pub fn same_folders(&self, other: &Self) -> bool {
        self.folders.iter().map(|(root, _)| root).eq(other.folders.iter().map(|(root, _)| root))
    }

    pub fn image(&self, path: &str) -> Image {
        let mut image = Image::exact(path);
        let named = Path::new(&image.key);
        if self.folders.iter().any(|(root, _)| inside(&image.key, root)) && safe_tree(named) {
            image.resolved = named.canonicalize().ok().and_then(|path| path.to_str().map(normal));
        }
        image
    }

    fn find_exact(&self, key: &str) -> Option<&AppRule> {
        self.exact.iter().find(|(selected, _)| selected == key).map(|(_, r)| r)
    }

    pub fn find(&self, image: &Image) -> Option<&AppRule> {
        self.find_exact(&image.key).or_else(|| {
            let resolved = image.resolved.as_ref()?;
            self.folders.iter().find(|(root, _)| inside(&image.key, root) && inside(resolved, root)).map(|(_, r)| r)
        })
    }

    pub fn verdict(&self, image: Option<&Image>, whole: bool) -> Verdict {
        match image.and_then(|image| self.find(image)) {
            Some(r) => Verdict::Rule { id: r.id.clone(), networks: Arc::new(r.networks.clone()), fallback: r.fallback, folder: r.folder },
            None => Verdict::unruled(whole),
        }
    }

    /// Used only for diagnostics. An ancestor never authorizes routing or firewall filters.
    pub fn ignored_parent(&self, ancestors: &[String]) -> Option<&AppRule> {
        ancestors.iter().find_map(|path| self.find_exact(&normal(path)).filter(|r| r.children))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, path: &str, children: bool) -> AppRule {
        AppRule { id: id.into(), name: id.into(), path: path.into(), folder: false, networks: vec!["n".into()], fallback: false, children, enabled: true }
    }

    #[test]
    fn version_numbers_are_part_of_the_executable_path() {
        let old = r"C:\Users\P\AppData\Local\Codex\app-1.0.9180\Codex.exe";
        let new = r"C:\Users\P\AppData\Local\Codex\app-1.0.9205\Codex.exe";
        let table = Table::new(&[rule("codex", old, false)]);
        assert!(table.find(&table.image(old)).is_some());
        assert!(table.find(&table.image(new)).is_none());
        assert!(table.find(&table.image(r"C:\Other\app-1.0.9180\Codex.exe")).is_none());
        #[cfg(windows)]
        assert!(table.find(&table.image("c:/USERS/p/AppData/Local/Codex/app-1.0.9180/codex.exe")).is_some());
        #[cfg(not(windows))]
        assert_ne!(normal("/usr/bin/Codex"), normal("/usr/bin/codex"));
    }

    #[test]
    fn legacy_parent_permission_is_diagnostic_only() {
        let codex = r"C:\Codex\Codex.exe";
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let mut chrome_rule = rule("chrome", chrome, false);
        chrome_rule.enabled = false;
        let codex_rule = rule("codex", codex, true);
        let table = Table::new(&[codex_rule.clone(), chrome_rule.clone()]);
        assert!(table.find(&table.image(chrome)).is_none());
        assert_eq!(table.verdict(Some(&table.image(chrome)), false), Verdict::Direct);
        assert_eq!(table.verdict(Some(&table.image(chrome)), true), Verdict::Auto);
        assert_eq!(table.verdict(None, false), Verdict::Direct);
        assert_eq!(table.ignored_parent(&[r"C:\Windows\explorer.exe".into(), codex.into()]).unwrap().id, "codex");

        chrome_rule.enabled = true;
        let table = Table::new(&[codex_rule, chrome_rule]);
        assert_eq!(table.find(&table.image(chrome)).unwrap().id, "chrome");
    }

    #[test]
    fn explicit_folder_rules_respect_boundaries_precedence_and_disabling() {
        // Windows runners can expose TEMP as an 8.3 alias. A folder rule requires
        // the real path, just as the folder picker supplies it.
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let dir = Path::new(&normal(temp.to_str().unwrap())).join(format!("tt-app-scope-{}", uuid::Uuid::new_v4()));
        let root = dir.join("Product");
        let deep = root.join("Child");
        let sibling = dir.join("Product beta");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let selected = deep.join("selected.exe");
        let different = root.join("different.exe");
        let elsewhere = sibling.join("chrome.exe");
        for file in [&selected, &different, &elsewhere] {
            std::fs::write(file, b"").unwrap();
        }
        let make = |id, path: &Path| AppRule { folder: true, ..rule(id, path.to_str().unwrap(), false) };
        let broad = make("folder", &root);
        let mut narrow = make("nested", &deep);
        let exe = AppRule { fallback: true, ..rule("exact", selected.to_str().unwrap(), false) };
        let matched = |table: Table, path: &Path| table.find(&table.image(path.to_str().unwrap())).map(|r| r.id.clone());
        let table = Table::new(&[broad.clone(), narrow.clone(), exe]);
        let image = table.image(selected.to_str().unwrap());
        assert!(matches!(table.verdict(Some(&image), false),
            Verdict::Rule { ref id, fallback: true, folder: false, .. } if id == "exact"
        ));
        assert_eq!(matched(Table::new(&[broad.clone(), narrow.clone()]), &selected).as_deref(), Some("nested"));
        assert_eq!(matched(Table::new(&[broad.clone()]), &different).as_deref(), Some("folder"));
        assert_eq!(matched(Table::new(&[broad.clone()]), &elsewhere), None);

        #[cfg(unix)]
        {
            let alias = root.join("link.exe");
            std::os::unix::fs::symlink(&elsewhere, &alias).unwrap();
            assert_eq!(matched(Table::new(std::slice::from_ref(&broad)), &alias), None);
        }
        narrow.enabled = false;
        assert_eq!(matched(Table::new(&[broad.clone(), narrow]), &selected).as_deref(), Some("folder"));
        assert!(folder_root(deep.join("..").to_str().unwrap()).is_none());
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(matched(Table::new(&[broad]), &selected), None);
    }
}
