use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};

use eframe::egui::Context;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    Show,
    Hide,
    Quit,
}

pub struct TrayController {
    _icon: TrayIcon,
    receiver: Receiver<TrayAction>,
}

impl TrayController {
    pub fn new(context: Context, quit_flag: Arc<AtomicBool>) -> Result<Self, String> {
        let show = MenuItem::with_id("show", "System Monitor", true, None);
        let hide = MenuItem::with_id("hide", "Hide to tray", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        menu.append(&show)
            .map_err(|error| format!("Could not add tray Show item: {error}"))?;
        menu.append(&hide)
            .map_err(|error| format!("Could not add tray Hide item: {error}"))?;
        menu.append(&quit)
            .map_err(|error| format!("Could not add tray Quit item: {error}"))?;

        let image = image::load_from_memory(include_bytes!("../icons/icon.png"))
            .map_err(|error| format!("Could not load tray icon: {error}"))?
            .into_rgba8();
        let (width, height) = image.dimensions();
        let icon = Icon::from_rgba(image.into_raw(), width, height)
            .map_err(|error| format!("Could not create tray icon: {error}"))?;

        let (sender, receiver) = mpsc::channel();
        set_menu_handler(sender.clone(), context.clone(), quit_flag);
        set_tray_handler(sender, context);

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .with_tooltip("System Monitor")
            .with_icon(icon)
            .build()
            .map_err(|error| format!("Could not create system tray icon: {error}"))?;

        Ok(Self {
            _icon: icon,
            receiver,
        })
    }

    pub fn try_recv(&self) -> Option<TrayAction> {
        self.receiver.try_recv().ok()
    }
}

fn set_menu_handler(sender: Sender<TrayAction>, context: Context, quit_flag: Arc<AtomicBool>) {
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let action = match event.id().as_ref() {
            "show" => TrayAction::Show,
            "hide" => TrayAction::Hide,
            "quit" => TrayAction::Quit,
            _ => return,
        };
        match action {
            TrayAction::Show => wake_main_window_show(),
            TrayAction::Quit => {
                quit_flag.store(true, Ordering::Release);
                wake_main_window_quit();
            }
            TrayAction::Hide => {}
        }
        let _ = sender.send(action);
        context.request_repaint();
    }));
}

fn set_tray_handler(sender: Sender<TrayAction>, context: Context) {
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let open = match event {
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => true,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => true,
            _ => false,
        };
        if open {
            wake_main_window_show();
            let _ = sender.send(TrayAction::Show);
            context.request_repaint();
        }
    }));
}

#[cfg(windows)]
fn find_main_hwnd() -> windows_sys::Win32::Foundation::HWND {
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = "System Monitor\0".encode_utf16().collect();
    unsafe { FindWindowW(ptr::null(), title.as_ptr()) }
}

#[cfg(windows)]
fn wake_main_window_show() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    let hwnd = find_main_hwnd();
    if !hwnd.is_null() {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(windows)]
fn wake_main_window_quit() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let hwnd = find_main_hwnd();
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

#[cfg(not(windows))]
fn wake_main_window_show() {}

#[cfg(not(windows))]
fn wake_main_window_quit() {}
