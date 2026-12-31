use eframe::egui::{Context, FontData, FontDefinitions, Id};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Script {
    Han,
    Kana,
    Hangul,
}

fn script_for(name: &str) -> Option<Script> {
    let mut han = false;
    for ch in name.chars() {
        match ch {
            '\u{3040}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => return Some(Script::Kana),
            '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}' => return Some(Script::Hangul),
            '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}' => han = true,
            _ => {}
        }
    }
    han.then_some(Script::Han)
}

#[derive(Default, Clone)]
struct State {
    requested: Vec<Script>,
    loaded: Vec<(&'static str, Arc<FontData>)>,
    changed: bool,
}

fn state_id() -> Id {
    Id::new("download-cjk-fonts")
}

/// The row that actually uses the name starts a single bounded background read.
#[cfg(windows)]
pub(super) fn request(ctx: &Context, name: &str) {
    if name.is_ascii() { return; }
    let Some(script) = script_for(name) else { return };
    let start = ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<State>(state_id());
        if state.requested.contains(&script) {
            false
        } else {
            state.requested.push(script);
            true
        }
    });
    if !start { return; }
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("TwinTunnel font loader".to_owned()).spawn(move || {
        let (tag, files): (_, &[&str]) = match script {
            Script::Han => ("Windows Han", &["msyh.ttc", "msjh.ttc", "simsun.ttc", "mingliu.ttc"]),
            Script::Kana => ("Windows Japanese", &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"]),
            Script::Hangul => ("Windows Korean", &["malgun.ttf", "gulim.ttc", "batang.ttc"]),
        };
        let Some(font) = system_font(files) else { return };
        ctx.data_mut(|data| {
            let state = data.get_temp_mut_or_default::<State>(state_id());
            state.loaded.push((tag, Arc::new(font)));
            state.changed = true;
        });
        ctx.request_repaint();
    });
}

#[cfg(windows)]
fn system_font(files: &[&str]) -> Option<FontData> {
    use std::{fs::File, io::Read, path::PathBuf};
    use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
    const MAX_FILE: u64 = 48 * 1024 * 1024;
    let mut path = [0u16; 260];
    // This gets the actual Windows directory, without using user environment paths.
    let len = unsafe { GetWindowsDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if len == 0 || len >= path.len() { return None; }
    let folder = PathBuf::from(String::from_utf16(&path[..len]).ok()?).join("Fonts");
    files.iter().find_map(|file| {
        let file = File::open(folder.join(file)).ok()?;
        let size = file.metadata().ok()?.len();
        if !(12..=MAX_FILE).contains(&size) { return None; }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 == size).then(|| FontData::from_owned(bytes))
    })
}

pub(super) fn changed(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<State>(state_id()).is_some_and(|state| state.changed))
}

pub(super) fn attach(ctx: &Context, fonts: &mut FontDefinitions) {
    let loaded = ctx.data_mut(|data| {
        data.get_temp::<State>(state_id()).map(|mut state| {
            state.changed = false;
            let loaded = state.loaded.clone();
            data.insert_temp(state_id(), state);
            loaded
        })
    });
    for (name, font) in loaded.into_iter().flatten() {
        if fonts.font_data.contains_key(name) { continue; }
        fonts.font_data.insert(name.to_owned(), font);
        for family in fonts.families.values_mut() {
            family.push(name.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filename_fallback_selects_script_without_loading_for_ascii_or_latin() {
        assert_eq!(script_for("Report.zip"), None);
        assert_eq!(script_for("café.pdf"), None);
        assert_eq!(script_for("文件.pdf"), Some(Script::Han));
        assert_eq!(script_for("東京の写真.zip"), Some(Script::Kana));
        assert_eq!(script_for("일기.txt"), Some(Script::Hangul));
    }
}
