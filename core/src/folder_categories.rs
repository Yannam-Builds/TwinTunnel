use anyhow::{ensure, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) fn parse_rules(text: &str) -> Result<BTreeMap<String, String>> {
    ensure!(text.len() <= 8192, "File extension rules are too long");
    let mut rules = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (extension, folder) = line.split_once('=').ok_or_else(|| anyhow::anyhow!("Write one rule per line in the form pdf=Manuals"))?;
        ensure!(rules.insert(extension.to_owned(), folder.to_owned()).is_none(), "File extensions must be unique");
    }
    checked_rules(rules)
}

/// A category is a folder name below the normal download destination.
pub(crate) fn checked_rules(rules: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    ensure!(rules.len() <= 64, "Use at most 64 file extension rules");
    let mut checked = BTreeMap::new();
    for (extension, folder) in rules {
        let extension = extension.trim().trim_start_matches('.').to_ascii_lowercase();
        ensure!(!extension.is_empty() && extension.len() <= 16
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "Use a file extension such as pdf or mp4");
        let folder = folder.trim();
        ensure!(valid_folder(folder), "Use a plain folder name");
        ensure!(checked.insert(extension, folder.to_owned()).is_none(), "File extensions must be unique");
    }
    Ok(checked)
}

fn valid_folder(folder: &str) -> bool {
    let stem = folder.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    !folder.is_empty() && folder.chars().count() <= 48
        && !folder.ends_with('.') && !folder.ends_with(' ')
        && !folder.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|tail| {
                tail.chars().count() == 1 && tail.chars().all(|c| matches!(c, '0'..='9' | '¹' | '²' | '³'))
            })
        })
}

pub(crate) fn destination(base: &Path, filename: &str, enabled: bool, rules: &BTreeMap<String, String>) -> PathBuf {
    if !enabled { return base.to_owned(); }
    let extension = Path::new(filename).extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    let folder = rules.get(&extension).filter(|folder| valid_folder(folder)).map(String::as_str)
        .unwrap_or(match extension.as_str() {
            "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" => "Videos",
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "Music",
            "pdf" | "doc" | "docx" | "txt" | "epub" | "xlsx" | "csv" | "pptx" | "odt" => "Documents",
            "exe" | "msi" | "dmg" | "deb" | "rpm" | "apk" | "iso" | "msix" => "Software",
            "zip" | "7z" | "rar" | "gz" | "xz" | "zst" | "tar" | "bz2" => "Archives",
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "heic" | "avif" => "Images",
            _ => "Other",
        });
    base.join(folder)
}

#[test]
fn folders_obey_opt_in_and_cannot_escape_the_download_root() {
    let base = Path::new("Downloads");
    let rules = checked_rules(BTreeMap::from([(".PDF".into(), "Manuals".into())])).unwrap();
    assert_eq!(destination(base, "manual.PDF", true, &rules), base.join("Manuals"));
    assert_eq!(destination(base, "manual.PDF", false, &rules), base);
    for invalid in ["..", ".", "../outside", r"C:\outside", "NUL.txt", "COM¹", "bad."] {
        let rules = BTreeMap::from([("pdf".into(), invalid.into())]);
        assert!(checked_rules(rules.clone()).is_err());
        assert_eq!(destination(base, "manual.PDF", true, &rules), base.join("Documents"));
    }
}
