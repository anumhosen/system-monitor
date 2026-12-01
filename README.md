# System Monitor

A native Rust desktop system monitor built with [egui](https://github.com/emilk/egui) and `sysinfo`. This is a separate Rust-only project; it does not use Tauri, a webview, JavaScript, or a frontend build step.

## Features

- Live CPU, memory, disk, network, and per-core metrics
- Dashboard with system details and top CPU processes
- Searchable process list with process details
- Confirm-before-terminate action for a selected process
- Rolling two-minute performance charts
- Light native interface styled after the original task manager shell
- Native OS title bar and system tray controls
- Left-click the tray icon to show the app; right-click for Show, Hide, and Quit
- Minimize or close to the tray
- Borderless taskbar companion overlay with click-through, always-on-top behavior
- Windows overlay is owned by the taskbar and reapplies topmost z-order so the taskbar cannot cover it
- Configurable overlay metrics, position, right offset, and refresh interval
- Saved settings and native vector-drawn navigation icons

## Requirements

- Rust stable toolchain
- On Windows, the Visual Studio C++ Build Tools (required by the native windowing dependencies)
- On Linux, GTK3, `libxdo`, and AppIndicator development packages for the system tray

## Run

From this project directory:

```powershell
cargo run
```

Build an optimized binary:

```powershell
cargo build --release
```

The `icons/` directory contains the app icon in PNG, ICO, and ICNS formats. The PNG is embedded as the native window icon.
Settings are stored in the user's configuration directory under `system-monitor/settings.json`.
