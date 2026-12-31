use std::{
    error::Error,
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    process::{Child, Command},
    ptr::null,
    sync::Arc,
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND},
    System::Threading::{CreateMutexW, GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};

const TRAY_WINDOW: &str = "TwinTunnel native preview tray supervisor";
const SHOW_PREVIEW: u32 = WM_APP + 1;

pub fn run(open_window: bool) -> Result<(), Box<dyn Error>> {
    let name: Vec<_> = TRAY_WINDOW.encode_utf16().chain([0]).collect();
    let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    let last_error = unsafe { GetLastError() };
    if raw.is_null() {
        return Err(io::Error::from_raw_os_error(last_error as i32).into());
    }
    let _instance = unsafe { OwnedHandle::from_raw_handle(raw) };
    if last_error == ERROR_ALREADY_EXISTS {
        if open_window {
            let hwnd = unsafe { FindWindowW(null(), name.as_ptr()) };
            if !hwnd.is_null() {
                unsafe {
                    PostMessageW(hwnd, SHOW_PREVIEW, 0, 0);
                }
            }
        }
        return Ok(());
    }

    let icon = crate::icon()?;
    let open = MenuItem::new("Open preview", true, None);
    let quit = MenuItem::new("Quit preview", true, None);
    let menu = Menu::with_items(&[&open, &quit])?;
    let tray = TrayIconBuilder::new()
        .with_tooltip(crate::TITLE)
        .with_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height)?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    let hwnd = tray.window_handle();
    if unsafe { SetWindowTextW(hwnd, name.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }

    let thread = unsafe { GetCurrentThreadId() };
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            unsafe {
                PostThreadMessageW(thread, SHOW_PREVIEW, 0, 0);
            }
        }
    }));
    let (open, quit) = (open.id().clone(), quit.id().clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let message = if event.id == open {
            SHOW_PREVIEW
        } else if event.id == quit {
            WM_CLOSE
        } else {
            return;
        };
        unsafe {
            PostThreadMessageW(thread, message, 0, 0);
        }
    })));

    // Closing the window exits the child and releases its renderer, even while the icon stays up.
    let mut child = None;
    if open_window {
        show(&mut child)?;
    }
    let result = pump(hwnd, &mut child);
    if let Some(mut child) = child {
        if child.try_wait()?.is_none() {
            child.kill()?;
            child.wait()?;
        }
    }
    result?;
    Ok(())
}

fn pump(hwnd: HWND, child: &mut Option<Child>) -> io::Result<()> {
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error()),
            0 => return Ok(()),
            _ => {}
        }
        if msg.hwnd.is_null() || msg.hwnd == hwnd {
            match msg.message {
                SHOW_PREVIEW => {
                    show(child)?;
                    continue;
                }
                WM_CLOSE => return Ok(()),
                _ => {}
            }
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn show(child: &mut Option<Child>) -> io::Result<()> {
    if let Some(child) = child {
        if child.try_wait()?.is_none() {
            unsafe {
                EnumWindows(Some(focus), child.id() as isize);
            }
            return Ok(());
        }
    }
    *child = Some(
        Command::new(std::env::current_exe()?)
            .arg("--window")
            .spawn()?,
    );
    Ok(())
}

unsafe extern "system" fn focus(hwnd: HWND, child_id: isize) -> i32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid != child_id as u32 || unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    if unsafe { IsIconic(hwnd) } != 0 {
        unsafe {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
    }
    unsafe {
        SetForegroundWindow(hwnd);
    }
    0
}
