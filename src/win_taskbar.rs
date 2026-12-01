pub struct TaskbarOverlayFrame<'a> {
    pub enabled: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub show_cpu: bool,
    pub show_ram: bool,
    pub show_network: bool,
    pub cpu_cores: &'a [f32],
    pub ram_percent: f32,
    pub ram_history: &'a [f32],
    pub upload_text: &'a str,
    pub download_text: &'a str,
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDeviceCaps,
        ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, LOGPIXELSX,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC, GdipCreatePen1,
        GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
        GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePen, GdipDeleteStringFormat,
        GdipDrawLine, GdipDrawLines, GdipDrawString, GdipFillRectangle, GdipGraphicsClear,
        GdipSetSmoothingMode, GdipSetStringFormatAlign, GdipSetStringFormatLineAlign,
        GdipSetTextRenderingHint, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
        GpFont, GpFontFamily, GpGraphics, GpPen, GpSolidFill, GpStringFormat, PointF, RectF,
        SmoothingModeAntiAlias, StringAlignmentNear, TextRenderingHintAntiAliasGridFit, UnitPixel,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
        GetSystemMetrics, PeekMessageW, RegisterClassExW, SetWindowPos, ShowWindow,
        TranslateMessage, UpdateLayeredWindow, HWND_TOPMOST, MSG, PM_REMOVE, SM_CXSCREEN,
        SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
        SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    use super::TaskbarOverlayFrame;

    const OVERLAY_CONTENT_HEIGHT: f32 = 36.0;
    const OVERLAY_HORIZONTAL_PADDING: f32 = 4.0;
    const OVERLAY_SECTION_GAP: f32 = 4.0;
    const RAM_SPARKLINE_WIDTH: f32 = 48.0;
    const NETWORK_RATES_WIDTH: f32 = 96.0;

    const COLOR_ACCENT: u32 = argb(255, 59, 130, 246);
    const COLOR_GREEN: u32 = argb(255, 22, 163, 74);
    const COLOR_ORANGE: u32 = argb(255, 217, 119, 6);
    const COLOR_RED: u32 = argb(255, 220, 38, 38);
    const COLOR_CPU_TRACK: u32 = argb(105, 70, 80, 95);
    const COLOR_RAM_FILL_LINE: u32 = argb(48, 59, 130, 246);
    const COLOR_UPLOAD: u32 = argb(255, 245, 158, 11);
    const COLOR_DOWNLOAD: u32 = argb(255, 96, 165, 250);

    const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
        ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    pub struct TaskbarOverlayHost {
        gdip_token: usize,
        hwnd: HWND,
        visible: bool,
    }

    impl Default for TaskbarOverlayHost {
        fn default() -> Self {
            Self::new()
        }
    }

    impl TaskbarOverlayHost {
        pub fn new() -> Self {
            let mut token = 0usize;
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: 0,
                SuppressBackgroundThread: 0,
                SuppressExternalCodecs: 0,
            };
            unsafe {
                let _ = GdiplusStartup(&mut token, &input, ptr::null_mut());
            }
            Self {
                gdip_token: token,
                hwnd: ptr::null_mut(),
                visible: false,
            }
        }

        pub fn update(&mut self, frame: &TaskbarOverlayFrame<'_>) -> Result<(), String> {
            self.pump_messages();
            if !frame.enabled || frame.width <= 0 || frame.height <= 0 {
                self.hide();
                return Ok(());
            }

            self.ensure_window()?;
            self.render_and_present(frame)?;
            self.pump_messages();
            Ok(())
        }

        pub fn pump_messages(&self) {
            if self.hwnd.is_null() {
                return;
            }
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        pub fn hide(&mut self) {
            if !self.hwnd.is_null() && self.visible {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
        }

        fn ensure_window(&mut self) -> Result<(), String> {
            if !self.hwnd.is_null() {
                return Ok(());
            }

            let class_name: Vec<u16> = "SystemMonitorTaskbarOverlay\0".encode_utf16().collect();
            let window_title: Vec<u16> = "System Monitor Overlay\0".encode_utf16().collect();
            let taskbar_class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();

            unsafe {
                let hinstance = GetModuleHandleW(ptr::null());
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(overlay_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: ptr::null_mut(),
                    hCursor: ptr::null_mut(),
                    hbrBackground: ptr::null_mut(),
                    lpszMenuName: ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                    hIconSm: ptr::null_mut(),
                };
                RegisterClassExW(&wc);

                let taskbar = FindWindowW(taskbar_class.as_ptr(), ptr::null());
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE;

                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    window_title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    taskbar,
                    ptr::null_mut(),
                    hinstance,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    return Err(format!(
                        "CreateWindowExW failed for taskbar overlay: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                self.hwnd = hwnd;
            }
            Ok(())
        }

        fn render_and_present(&mut self, frame: &TaskbarOverlayFrame<'_>) -> Result<(), String> {
            unsafe {
                let screen_dc = GetDC(ptr::null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC(NULL) failed".to_owned());
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    ReleaseDC(ptr::null_mut(), screen_dc);
                    return Err("CreateCompatibleDC failed".to_owned());
                }

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: frame.width,
                        biHeight: -frame.height,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        biSizeImage: 0,
                        biXPelsPerMeter: 0,
                        biYPelsPerMeter: 0,
                        biClrUsed: 0,
                        biClrImportant: 0,
                    },
                    bmiColors: [Default::default()],
                };

                let mut bits: *mut c_void = ptr::null_mut();
                let dib: HBITMAP = CreateDIBSection(
                    mem_dc,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits,
                    ptr::null_mut(),
                    0,
                );
                if dib.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(ptr::null_mut(), screen_dc);
                    return Err("CreateDIBSection failed".to_owned());
                }

                let old_obj = SelectObject(mem_dc, dib as _);
                draw_overlay_gdip(mem_dc, frame);

                let pt_dst = POINT {
                    x: frame.x,
                    y: frame.y,
                };
                let size = SIZE {
                    cx: frame.width,
                    cy: frame.height,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };

                let ok = UpdateLayeredWindow(
                    self.hwnd,
                    screen_dc,
                    &pt_dst,
                    &size,
                    mem_dc,
                    &pt_src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );

                SelectObject(mem_dc, old_obj);
                DeleteObject(dib as _);
                DeleteDC(mem_dc);
                ReleaseDC(ptr::null_mut(), screen_dc);

                if ok == 0 {
                    return Err(format!(
                        "UpdateLayeredWindow failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }

                if !self.visible {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.visible = true;
                }
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            Ok(())
        }
    }

    impl Drop for TaskbarOverlayHost {
        fn drop(&mut self) {
            unsafe {
                if !self.hwnd.is_null() {
                    DestroyWindow(self.hwnd);
                    self.hwnd = ptr::null_mut();
                }
                if self.gdip_token != 0 {
                    GdiplusShutdown(self.gdip_token);
                    self.gdip_token = 0;
                }
            }
        }
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn draw_overlay_gdip(hdc: HDC, frame: &TaskbarOverlayFrame<'_>) {
        let mut graphics: *mut GpGraphics = ptr::null_mut();
        if GdipCreateFromHDC(hdc, &mut graphics) != 0 || graphics.is_null() {
            return;
        }
        GdipGraphicsClear(graphics, 0);
        GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAliasGridFit);

        let scale = frame.scale.max(0.5);
        let logical_height = frame.height as f32 / scale;
        let content_top = ((logical_height - OVERLAY_CONTENT_HEIGHT) * 0.5).max(0.0);
        let mut cursor_x = OVERLAY_HORIZONTAL_PADDING;
        let mut drawn_any = false;

        if frame.show_cpu {
            cursor_x += draw_cpu_bars_gdip(graphics, cursor_x, content_top, scale, frame.cpu_cores);
            drawn_any = true;
        }
        if frame.show_ram {
            if drawn_any {
                cursor_x += OVERLAY_SECTION_GAP;
            }
            draw_ram_sparkline_gdip(
                graphics,
                cursor_x,
                content_top,
                scale,
                frame.ram_percent,
                frame.ram_history,
            );
            cursor_x += RAM_SPARKLINE_WIDTH;
            drawn_any = true;
        }
        if frame.show_network {
            if drawn_any {
                cursor_x += OVERLAY_SECTION_GAP;
            }
            draw_network_rates_gdip(
                graphics,
                cursor_x,
                content_top,
                scale,
                frame.upload_text,
                frame.download_text,
            );
        }

        GdipDeleteGraphics(graphics);
    }

    unsafe fn fill_rect(graphics: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let mut brush: *mut GpSolidFill = ptr::null_mut();
        if GdipCreateSolidFill(color, &mut brush) == 0 && !brush.is_null() {
            GdipFillRectangle(graphics, brush as *mut GpBrush, x, y, w, h);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    unsafe fn draw_cpu_bars_gdip(
        graphics: *mut GpGraphics,
        left_x: f32,
        top_y: f32,
        scale: f32,
        cores: &[f32],
    ) -> f32 {
        let bar_width = if cores.len() > 32 {
            3.0
        } else if cores.len() > 16 {
            4.0
        } else if cores.len() > 8 {
            5.0
        } else {
            6.0
        };
        let gap = 1.5;
        let total_width =
            (cores.len().max(1) as f32 * (bar_width + gap) - gap).max(bar_width);
        let bottom_y = top_y + OVERLAY_CONTENT_HEIGHT;

        for (index, usage) in cores.iter().enumerate() {
            let x = (left_x + index as f32 * (bar_width + gap)) * scale;
            let w = bar_width * scale;
            fill_rect(
                graphics,
                x,
                top_y * scale,
                w,
                OVERLAY_CONTENT_HEIGHT * scale,
                COLOR_CPU_TRACK,
            );

            let clamped = usage.clamp(4.0, 100.0);
            let h = OVERLAY_CONTENT_HEIGHT * clamped / 100.0;
            let color = if *usage >= 90.0 {
                COLOR_RED
            } else if *usage >= 70.0 {
                COLOR_ORANGE
            } else if *usage >= 40.0 {
                COLOR_ACCENT
            } else {
                COLOR_GREEN
            };
            fill_rect(
                graphics,
                x,
                (bottom_y - h) * scale,
                w,
                h * scale,
                color,
            );
        }

        total_width
    }

    unsafe fn draw_ram_sparkline_gdip(
        graphics: *mut GpGraphics,
        left_x: f32,
        top_y: f32,
        scale: f32,
        current: f32,
        history: &[f32],
    ) {
        let values: Vec<f32> = if history.is_empty() {
            vec![current]
        } else {
            history.iter().rev().take(16).copied().collect::<Vec<_>>().into_iter().rev().collect()
        };
        if values.is_empty() {
            return;
        }

        let bottom_y = top_y + OVERLAY_CONTENT_HEIGHT;
        let denom = values.len().saturating_sub(1).max(1) as f32;
        let points: Vec<PointF> = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let x = (left_x + RAM_SPARKLINE_WIDTH * index as f32 / denom) * scale;
                let y = (bottom_y
                    - (value.clamp(4.0, 100.0) / 100.0) * (OVERLAY_CONTENT_HEIGHT - 2.0)
                    - 1.0)
                    * scale;
                PointF { X: x, Y: y }
            })
            .collect();

        let mut fill_pen: *mut GpPen = ptr::null_mut();
        if GdipCreatePen1(COLOR_RAM_FILL_LINE, 1.0 * scale, UnitPixel, &mut fill_pen) == 0
            && !fill_pen.is_null()
        {
            let scaled_bottom = bottom_y * scale;
            for pt in &points {
                GdipDrawLine(graphics, fill_pen, pt.X, pt.Y, pt.X, scaled_bottom);
            }
            GdipDeletePen(fill_pen);
        }

        if points.len() > 1 {
            let mut line_pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(COLOR_ACCENT, 1.5 * scale, UnitPixel, &mut line_pen) == 0
                && !line_pen.is_null()
            {
                GdipDrawLines(graphics, line_pen, points.as_ptr(), points.len() as i32);
                GdipDeletePen(line_pen);
            }
        }
    }

    unsafe fn draw_network_rates_gdip(
        graphics: *mut GpGraphics,
        left_x: f32,
        top_y: f32,
        scale: f32,
        upload_text: &str,
        download_text: &str,
    ) {
        let font_family_name: Vec<u16> = "Consolas\0".encode_utf16().collect();
        let mut family: *mut GpFontFamily = ptr::null_mut();
        if GdipCreateFontFamilyFromName(font_family_name.as_ptr(), ptr::null_mut(), &mut family) != 0
            || family.is_null()
        {
            return;
        }

        let mut font: *mut GpFont = ptr::null_mut();
        if GdipCreateFont(family, 12.5 * scale, 0, UnitPixel, &mut font) != 0 || font.is_null() {
            GdipDeleteFontFamily(family);
            return;
        }

        let mut format: *mut GpStringFormat = ptr::null_mut();
        if GdipCreateStringFormat(0, 0, &mut format) == 0 && !format.is_null() {
            GdipSetStringFormatAlign(format, StringAlignmentNear);
            GdipSetStringFormatLineAlign(format, StringAlignmentNear);

            let row_height = OVERLAY_CONTENT_HEIGHT * 0.5;
            let upload_rect = RectF {
                X: left_x * scale,
                Y: (top_y + 1.0) * scale,
                Width: NETWORK_RATES_WIDTH * scale,
                Height: row_height * scale,
            };
            let download_rect = RectF {
                X: left_x * scale,
                Y: (top_y + row_height - 1.0) * scale,
                Width: NETWORK_RATES_WIDTH * scale,
                Height: row_height * scale,
            };

            draw_text_line(graphics, font, format, upload_text, &upload_rect, COLOR_UPLOAD);
            draw_text_line(
                graphics,
                font,
                format,
                download_text,
                &download_rect,
                COLOR_DOWNLOAD,
            );
            GdipDeleteStringFormat(format);
        }

        GdipDeleteFont(font);
        GdipDeleteFontFamily(family);
    }

    unsafe fn draw_text_line(
        graphics: *mut GpGraphics,
        font: *mut GpFont,
        format: *mut GpStringFormat,
        text: &str,
        rect: &RectF,
        color: u32,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut brush: *mut GpSolidFill = ptr::null_mut();
        if GdipCreateSolidFill(color, &mut brush) == 0 && !brush.is_null() {
            GdipDrawString(
                graphics,
                wide.as_ptr(),
                wide.len() as i32,
                font,
                rect,
                format,
                brush as *mut GpBrush,
            );
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }

    pub fn primary_monitor_metrics() -> (f32, f32, f32) {
        unsafe {
            let px_w = GetSystemMetrics(SM_CXSCREEN).max(1) as f32;
            let px_h = GetSystemMetrics(SM_CYSCREEN).max(1) as f32;
            let dc = GetDC(ptr::null_mut());
            let dpi = if dc.is_null() {
                96.0
            } else {
                let val = GetDeviceCaps(dc, LOGPIXELSX as i32);
                ReleaseDC(ptr::null_mut(), dc);
                if val > 0 { val as f32 } else { 96.0 }
            };
            let scale = (dpi / 96.0).max(0.5);
            (px_w / scale, px_h / scale, scale)
        }
    }

    pub fn set_start_with_windows(enabled: bool) -> Result<(), String> {
        const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0";
        const VALUE_NAME: &str = "SystemMonitor\0";

        let subkey: Vec<u16> = RUN_KEY.encode_utf16().collect();
        let value_name: Vec<u16> = VALUE_NAME.encode_utf16().collect();

        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if status != ERROR_SUCCESS {
                return Err(format!("Could not open Windows startup registry key (error {status})"));
            }

            let result = if enabled {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("Could not resolve executable path: {e}"))?;
                let cmd = format!("\"{}\" --minimized\0", exe.display());
                let wide: Vec<u16> = cmd.encode_utf16().collect();
                let byte_len = (wide.len() * 2) as u32;
                let set_status = RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    byte_len,
                );
                if set_status != ERROR_SUCCESS {
                    Err(format!("Could not write Windows startup entry (error {set_status})"))
                } else {
                    Ok(())
                }
            } else {
                let del_status = RegDeleteValueW(hkey, value_name.as_ptr());
                // ERROR_FILE_NOT_FOUND (2) means it's already removed.
                if del_status != ERROR_SUCCESS && del_status != 2 {
                    Err(format!("Could not remove Windows startup entry (error {del_status})"))
                } else {
                    Ok(())
                }
            };

            RegCloseKey(hkey);
            result
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::TaskbarOverlayFrame;

    #[derive(Default)]
    pub struct TaskbarOverlayHost;

    impl TaskbarOverlayHost {
        pub fn new() -> Self {
            Self
        }

        pub fn update(&mut self, _frame: &TaskbarOverlayFrame<'_>) -> Result<(), String> {
            Ok(())
        }

        pub fn hide(&mut self) {}
    }

    pub fn primary_monitor_metrics() -> (f32, f32, f32) {
        (1920.0, 1080.0, 1.0)
    }

    pub fn set_start_with_windows(_enabled: bool) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{primary_monitor_metrics, set_start_with_windows, TaskbarOverlayHost};
