//! Observe Microsoft's taskbar readiness message on our own windows. Explorer can
//! recreate a button while a window is open, so a new message also invalidates the displayed state.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tokio::sync::oneshot;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_INDETERMINATE,
    TBPF_NOPROGRESS, TBPF_NORMAL};
use windows_sys::Win32::Foundation::{HWND as RawHwnd, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{RegisterWindowMessageW, WM_NCDESTROY};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target(usize, u64);

static READY: Mutex<BTreeMap<usize, u64>> = Mutex::new(BTreeMap::new());
static MESSAGE: OnceLock<u32> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Called on the window's owning thread before showing it.
pub(crate) fn attach(hwnd: usize) {
    let message = *MESSAGE.get_or_init(|| {
        let name: Vec<_> = "TaskbarButtonCreated".encode_utf16().chain([0]).collect();
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    });
    if message != 0 {
        // A common-controls subclass only observes this process's own window.
        unsafe { SetWindowSubclass(hwnd as RawHwnd, Some(window_message), 1, message as usize) };
    }
}

unsafe extern "system" fn window_message(
    hwnd: RawHwnd,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    ready_message: usize,
) -> LRESULT {
    if message as usize == ready_message {
        READY.lock().unwrap_or_else(|e| e.into_inner())
            .insert(hwnd as usize, NEXT.fetch_add(1, Ordering::Relaxed));
    } else if message == WM_NCDESTROY {
        READY.lock().unwrap_or_else(|e| e.into_inner()).remove(&(hwnd as usize));
        unsafe { RemoveWindowSubclass(hwnd, Some(window_message), id) };
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub(crate) fn targets() -> Vec<Target> {
    READY.lock().unwrap_or_else(|e| e.into_inner())
        .iter().map(|(&window, &button)| Target(window, button)).collect()
}

type Progress = Option<Option<u8>>;

pub(crate) struct Indicator {
    pub(crate) target: Target,
    applied: Option<Progress>,
    pending: Option<(Progress, oneshot::Receiver<bool>)>,
    retry_at: Option<Instant>,
    delay: Duration,
}

const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(30);

impl Indicator {
    pub(crate) fn new(target: Target) -> Self {
        Self {
            target,
            applied: Some(None), // Windows starts a newly created button with no progress.
            pending: None,
            retry_at: None,
            delay: RETRY_FIRST,
        }
    }

    pub(crate) fn update(&mut self, app: &AppHandle, progress: Progress, now: Instant) {
        let target = self.target;
        self.poll(progress, now, |progress| {
            set_progress(app, target, progress).ok()
        });
    }

    fn poll(
        &mut self,
        progress: Progress,
        now: Instant,
        dispatch: impl FnOnce(Progress) -> Option<oneshot::Receiver<bool>>,
    ) {
        if let Some((sent, result)) = &mut self.pending {
            let sent = *sent;
            match result.try_recv() {
                Ok(true) => {
                    self.applied = Some(sent);
                    self.retry_at = None;
                    self.delay = RETRY_FIRST;
                }
                Ok(false) | Err(oneshot::error::TryRecvError::Closed) => self.retry(now),
                Err(oneshot::error::TryRecvError::Empty) => return,
            }
            self.pending = None;
        }
        if self.applied == Some(progress) || self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        if let Some(result) = dispatch(progress) {
            self.pending = Some((progress, result));
        } else {
            self.retry(now);
        }
    }

    fn retry(&mut self, now: Instant) {
        // The Shell may have accepted the state change and refused the value.
        // Until a complete update succeeds, even our old value is uncertain.
        self.applied = None;
        self.retry_at = Some(now + self.delay);
        self.delay = (self.delay * 2).min(RETRY_MAX);
    }
}

fn set_progress(
    app: &AppHandle,
    target: Target,
    progress: Progress,
) -> tauri::Result<oneshot::Receiver<bool>> {
    let (complete, result) = oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = complete.send(apply_progress(target, progress));
    })?;
    Ok(result)
}

fn apply_progress(target: Target, progress: Progress) -> bool {
    let Target(window, button) = target;
    if READY.lock().unwrap_or_else(|e| e.into_inner()).get(&window) != Some(&button) {
        return false;
    }
    // A native-first run may have created only the tray on Tauri's window thread.
    // Balance COM initialization on that thread even when it was initialized earlier.
    unsafe {
        let hwnd = HWND(window as _);
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return false;
        }
        let applied: windows::core::Result<()> = (|| {
            let bar =
                CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            bar.HrInit()?;
            let status = match progress {
                None => TBPF_NOPROGRESS,
                Some(None) => TBPF_INDETERMINATE,
                Some(Some(_)) => TBPF_NORMAL,
            };
            bar.SetProgressState(hwnd, status)?;
            if let Some(Some(percent)) = progress {
                bar.SetProgressValue(hwnd, u64::from(percent), 100)?;
            }
            Ok(())
        })();
        CoUninitialize();
        applied.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_progress_retries_until_the_shell_confirms() {
        let now = Instant::now();
        let mut indicator = Indicator::new(Target(1, 0));
        let (send, receive) = oneshot::channel();
        indicator.poll(Some(Some(42)), now, |_| Some(receive));
        indicator.poll(None, now, |_| panic!("An update is still pending"));
        assert_eq!(indicator.applied, Some(None));

        send.send(true).unwrap();
        let (send, receive) = oneshot::channel();
        indicator.poll(None, now, |progress| {
            assert_eq!(progress, None);
            Some(receive)
        });
        assert_eq!(indicator.applied, Some(Some(Some(42))));

        send.send(false).unwrap();
        indicator.poll(None, now, |_| panic!("The first retry is delayed"));
        assert_eq!(indicator.applied, None);
        let (send, receive) = oneshot::channel();
        indicator.poll(None, now + RETRY_FIRST, |_| Some(receive));
        send.send(true).unwrap();
        indicator.poll(None, now + RETRY_FIRST, |_| {
            panic!("The Shell confirmed the clear")
        });
        assert_eq!(indicator.applied, Some(None));
    }

    #[test]
    fn taskbar_retry_delay_caps_and_uses_the_latest_state() {
        let mut now = Instant::now();
        let mut indicator = Indicator::new(Target(1, 0));
        for _ in 0..8 {
            indicator.poll(Some(Some(42)), now, |_| None);
            now = indicator.retry_at.unwrap();
        }
        assert_eq!(indicator.delay, RETRY_MAX);
        indicator.poll(Some(None), now, |progress| {
            assert_eq!(progress, Some(None));
            None
        });
        assert_eq!(indicator.retry_at, Some(now + RETRY_MAX));
    }
}
