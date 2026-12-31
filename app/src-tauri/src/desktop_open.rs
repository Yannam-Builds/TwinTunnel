//! All shell actions use the desktop user's ordinary token, including when routing is active.
//! Only reveal and HTTP(S) are available to the webview. File open is a toast action.
use anyhow::{bail, ensure, Result};
use std::ffi::OsStr;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Reveal,
    Web,
    #[cfg(windows)]
    File,
    #[cfg(windows)]
    Folder,
    #[cfg(all(windows, feature = "native-ui"))]
    NativeReveal,
}

#[cfg(windows)]
const ACTIONS: &[(&str, Action)] = &[
    ("reveal", Action::Reveal),
    ("web", Action::Web),
    ("file", Action::File),
    ("folder", Action::Folder),
    #[cfg(feature = "native-ui")]
    ("native-reveal", Action::NativeReveal),
];

fn web_url(target: &OsStr) -> Result<url::Url> {
    let Some(text) = target.to_str() else { bail!("Invalid web address") };
    let url = url::Url::parse(text)?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.has_host()
            && url.username().is_empty() && url.password().is_none(),
        "Choose a public HTTP or HTTPS address without credentials"
    );
    Ok(url)
}

impl Action {
    pub(super) fn run(self, target: &OsStr) -> Result<()> {
        #[cfg(windows)]
        if ttcore::elevate::process_elevated()? {
            let switch = ACTIONS.iter().find(|(_, action)| *action == self).unwrap().0;
            return ttcore::elevate::start_as_desktop_user(
                &std::env::current_exe()?,
                &["--desktop-open".as_ref(), switch.as_ref(), target],
                Some(20_000),
            );
        }
        self.open(target)
    }

    fn open(self, target: &OsStr) -> Result<()> {
        if self == Self::Web {
            return Ok(tauri_plugin_opener::open_url(web_url(target)?.as_str(), None::<&str>)?);
        }
        let path = Path::new(target);
        ensure!(path.is_absolute(), "Choose an absolute file path");
        match self {
            Self::Reveal => tauri_plugin_opener::reveal_item_in_dir(path)?,
            #[cfg(all(windows, feature = "native-ui"))]
            Self::NativeReveal => super::native::reveal_completed_file(path).map_err(anyhow::Error::msg)?,
            #[cfg(windows)]
            Self::File if path.is_file() => tauri_plugin_opener::open_path(path, None::<&str>)?,
            #[cfg(windows)]
            Self::Folder if path.is_dir() => tauri_plugin_opener::open_path(path, None::<&str>)?,
            _ => bail!("The downloaded file or folder is unavailable"),
        }
        Ok(())
    }
}

/// Process only the fixed operation and one target, before loading settings or starting the app.
#[cfg(windows)]
pub(super) fn helper_mode() -> Option<Result<()>> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != "--desktop-open" { return None; }
    Some((|| {
        ensure!(!ttcore::elevate::process_elevated()?, "Refusing an elevated shell action");
        let (Some(verb), Some(target), None) = (args.next(), args.next(), args.next()) else {
            bail!("Invalid desktop action");
        };
        let Some((_, action)) = ACTIONS.iter().find(|(name, _)| verb == *name) else {
            bail!("Unknown desktop action");
        };
        action.open(&target)
    })())
}

async fn dispatch(action: Action, target: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || action.run(target.as_ref()))
        .await.map_err(|_| "Could not contact the desktop".to_owned())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn reveal_item(path: String) -> Result<(), String> {
    dispatch(Action::Reveal, path).await
}

#[tauri::command]
pub(super) async fn open_web(url: String) -> Result<(), String> {
    // Validate before passing a web address to another process.
    let parsed = web_url(url.as_ref()).map_err(|error| error.to_string())?;
    dispatch(Action::Web, parsed.into()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_actions_are_limited_to_http_and_https_without_credentials() {
        for target in ["http://example.test/", "https://example.test/?x=1"] {
            assert!(web_url(target.as_ref()).is_ok());
        }
        for target in ["file:///example", "custom:example", "https://user@example.test/", "relative"] {
            assert!(web_url(target.as_ref()).is_err());
        }
    }

    #[test]
    fn relative_reveal_is_rejected_before_contacting_the_shell() {
        assert!(Action::Reveal.open("relative.txt".as_ref()).is_err());
    }
}
