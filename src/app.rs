use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Vec2};

use crate::metrics::{MetricSample, Metrics, ProcessInfo};
use crate::settings::{AppSettings, OverlayPosition, ThemeMode};
use crate::tray::{TrayAction, TrayController};
#[cfg(windows)]
use crate::win_taskbar::{primary_monitor_metrics, TaskbarOverlayFrame, TaskbarOverlayHost};

#[derive(Clone, Copy)]
struct ThemePalette {
    bg: Color32,
    panel: Color32,
    panel_alt: Color32,
    chart_bg: Color32,
    border: Color32,
    text: Color32,
    strong_text: Color32,
    muted: Color32,
    accent: Color32,
    purple: Color32,
    green: Color32,
    orange: Color32,
    red: Color32,
}

impl ThemePalette {
    fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg: Color32::from_rgb(11, 13, 16),
                panel: Color32::from_rgb(18, 21, 25),
                panel_alt: Color32::from_rgb(23, 26, 31),
                chart_bg: Color32::from_rgb(15, 18, 22),
                border: Color32::from_rgb(35, 40, 48),
                text: Color32::from_rgb(230, 233, 239),
                strong_text: Color32::from_rgb(245, 247, 250),
                muted: Color32::from_rgb(139, 148, 163),
                accent: Color32::from_rgb(91, 141, 239),
                purple: Color32::from_rgb(167, 139, 250),
                green: Color32::from_rgb(74, 222, 128),
                orange: Color32::from_rgb(245, 180, 97),
                red: Color32::from_rgb(240, 108, 108),
            },
            ThemeMode::Light => Self {
                bg: Color32::from_rgb(245, 247, 250),
                panel: Color32::from_rgb(255, 255, 255),
                panel_alt: Color32::from_rgb(238, 241, 246),
                chart_bg: Color32::from_rgb(248, 250, 252),
                border: Color32::from_rgb(219, 224, 232),
                text: Color32::from_rgb(30, 41, 59),
                strong_text: Color32::from_rgb(15, 23, 42),
                muted: Color32::from_rgb(100, 116, 139),
                accent: Color32::from_rgb(59, 130, 246),
                purple: Color32::from_rgb(139, 92, 246),
                green: Color32::from_rgb(22, 163, 74),
                orange: Color32::from_rgb(217, 119, 6),
                red: Color32::from_rgb(220, 38, 38),
            },
        }
    }
}

#[cfg(not(windows))]
const OVERLAY_ID: &str = "system-monitor-overlay";
const OVERLAY_HEIGHT: f32 = 40.0;
const OVERLAY_CONTENT_HEIGHT: f32 = 36.0;
const OVERLAY_HORIZONTAL_PADDING: f32 = 4.0;
const OVERLAY_SECTION_GAP: f32 = 4.0;
const RAM_SPARKLINE_WIDTH: f32 = 48.0;
const NETWORK_RATES_WIDTH: f32 = 96.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortColumn {
    Name,
    Pid,
    Cpu,
    Memory,
    Status,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Processes,
    Performance,
    Settings,
}

#[derive(Clone, Copy)]
enum UiIcon {
    Dashboard,
    Processes,
    Performance,
    Settings,
}

pub struct SystemMonitorApp {
    metrics: Arc<Mutex<Metrics>>,
    shared_settings: Arc<Mutex<AppSettings>>,
    worker_running: Arc<AtomicBool>,
    tray: TrayController,
    tray_hidden: bool,
    quit_requested: Arc<AtomicBool>,
    settings: AppSettings,
    settings_error: Option<String>,
    page: Page,
    search: String,
    sort_column: SortColumn,
    sort_ascending: bool,
    selected_pid: Option<u32>,
    confirm_terminate: Option<ProcessInfo>,
    notice: Option<(String, Instant)>,
}

impl Drop for SystemMonitorApp {
    fn drop(&mut self) {
        self.worker_running.store(false, Ordering::Release);
    }
}

impl SystemMonitorApp {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        start_minimized: bool,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let quit_requested = Arc::new(AtomicBool::new(false));
        let tray = TrayController::new(context.egui_ctx.clone(), Arc::clone(&quit_requested))
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, error))?;
        let (settings, settings_error) = match AppSettings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (AppSettings::default(), Some(error)),
        };
        configure_style(&context.egui_ctx, settings.theme);

        let metrics = Arc::new(Mutex::new(Metrics::new()));
        let shared_settings = Arc::new(Mutex::new(settings.clone()));
        let worker_running = Arc::new(AtomicBool::new(true));

        let bg_metrics = Arc::clone(&metrics);
        let bg_settings = Arc::clone(&shared_settings);
        let bg_running = Arc::clone(&worker_running);
        let bg_ctx = context.egui_ctx.clone();

        std::thread::spawn(move || {
            #[cfg(windows)]
            let mut overlay_host = TaskbarOverlayHost::new();
            let mut last_refresh = Instant::now();
            let mut force_overlay_redraw = true;

            while bg_running.load(Ordering::Acquire) {
                let current_settings = bg_settings
                    .lock()
                    .map(|guard| guard.clone())
                    .unwrap_or_default();
                let interval =
                    Duration::from_millis(u64::from(current_settings.update_interval_ms.max(500)));

                if last_refresh.elapsed() >= interval {
                    let elapsed = last_refresh.elapsed();
                    if let Ok(mut m) = bg_metrics.lock() {
                        m.refresh(elapsed);
                    }
                    last_refresh = Instant::now();
                    force_overlay_redraw = true;
                    bg_ctx.request_repaint();
                }

                #[cfg(windows)]
                {
                    if force_overlay_redraw {
                        force_overlay_redraw = false;
                        if !current_settings.overlay_enabled {
                            overlay_host.hide();
                        } else if let Ok(m) = bg_metrics.lock() {
                            let overlay = build_overlay_metrics(&m);
                            let (mon_w, mon_h, scale) = primary_monitor_metrics();
                            let width = overlay_width(&current_settings, overlay.cpu_cores.len());
                            let position = overlay_position(
                                &current_settings,
                                Vec2::new(mon_w, mon_h),
                                width,
                            );
                            let upload_text =
                                format!("↑ {}", format_network_speed(overlay.network_transmitted));
                            let download_text =
                                format!("↓ {}", format_network_speed(overlay.network_received));
                            let frame = TaskbarOverlayFrame {
                                enabled: current_settings.overlay_enabled,
                                x: (position[0] * scale).round() as i32,
                                y: (position[1] * scale).round() as i32,
                                width: (width * scale).round().max(1.0) as i32,
                                height: (OVERLAY_HEIGHT * scale).round().max(1.0) as i32,
                                scale,
                                show_cpu: current_settings.show_cpu,
                                show_ram: current_settings.show_ram,
                                show_network: current_settings.show_network,
                                cpu_cores: &overlay.cpu_cores,
                                ram_percent: overlay.ram_percent,
                                ram_history: &overlay.ram_history,
                                upload_text: &upload_text,
                                download_text: &download_text,
                            };
                            if let Err(error) = overlay_host.update(&frame) {
                                eprintln!("Could not update transparent taskbar overlay: {error}");
                            }
                        }
                    } else {
                        overlay_host.pump_messages();
                    }
                }

                std::thread::sleep(Duration::from_millis(100));
            }
        });

        Ok(Self {
            metrics,
            shared_settings,
            worker_running,
            tray,
            tray_hidden: start_minimized,
            quit_requested,
            settings,
            settings_error,
            page: Page::Overview,
            search: String::new(),
            sort_column: SortColumn::Cpu,
            sort_ascending: false,
            selected_pid: None,
            confirm_terminate: None,
            notice: None,
        })
    }

    fn palette(&self) -> ThemePalette {
        ThemePalette::for_mode(self.settings.theme)
    }

    fn side_bar(&mut self, context: &egui::Context, metrics: &Metrics) {
        let p = self.palette();
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(206.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin {
                        left: 6,
                        right: 6,
                        top: 8,
                        bottom: 10,
                    })
                    .stroke(Stroke::new(1.0_f32, p.border)),
            )
            .show(context, |ui| {
                self.nav_button(ui, Page::Overview, UiIcon::Dashboard, "Dashboard", &p);
                self.nav_button(ui, Page::Processes, UiIcon::Processes, "Processes", &p);
                self.nav_button(ui, Page::Performance, UiIcon::Performance, "Performance", &p);
                self.nav_button(ui, Page::Settings, UiIcon::Settings, "Settings", &p);

                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.separator();
                    telemetry_line(ui, "Processes", &metrics.process_count().to_string(), &p);
                    telemetry_line(
                        ui,
                        "CPU",
                        &format!("{:.0}%", metrics.latest().cpu_percent),
                        &p,
                    );
                    telemetry_line(
                        ui,
                        "Memory",
                        &format!(
                            "{:.0}%",
                            percent(metrics.latest().memory_used, metrics.latest().memory_total)
                        ),
                        &p,
                    );
                });
            });
    }

    fn nav_button(
        &mut self,
        ui: &mut egui::Ui,
        page: Page,
        icon: UiIcon,
        title: &str,
        p: &ThemePalette,
    ) {
        let active = self.page == page;
        let response =
            ui.allocate_response(Vec2::new(ui.available_width(), 36.0), egui::Sense::click());
        let fill = if active {
            p.panel_alt
        } else if response.hovered() {
            p.bg
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(response.rect, 5.0, fill);
        if active {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(response.rect.left(), response.rect.center().y - 8.0),
                    Vec2::new(2.0, 16.0),
                ),
                1.0,
                p.accent,
            );
        }
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(response.rect.left() + 13.0, response.rect.center().y - 8.0),
            Vec2::splat(16.0),
        );
        draw_icon_at(
            ui.painter(),
            icon_rect,
            icon,
            if active { p.accent } else { p.muted },
        );
        ui.painter().text(
            egui::pos2(response.rect.left() + 40.0, response.rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(12.0),
            if active { p.strong_text } else { p.muted },
        );
        if response.clicked() {
            self.page = page;
        }
        ui.add_space(4.0);
    }

    fn content(&mut self, context: &egui::Context, metrics: &Metrics) {
        let p = self.palette();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(20.0))
            .show(context, |ui| match self.page {
                Page::Overview => self.overview(ui, metrics, &p),
                Page::Processes => self.processes_page(ui, metrics, &p),
                Page::Performance => self.performance_page(ui, metrics, &p),
                Page::Settings => self.settings_page(ui, context, metrics, &p),
            });
    }

    fn overview(&mut self, ui: &mut egui::Ui, metrics: &Metrics, p: &ThemePalette) {
        self.page_header(
            ui,
            metrics,
            p,
            "Overview",
            "Live system health and resource utilization",
        );
        ui.add_space(16.0);

        let sample = metrics.latest().clone();
        let history: Vec<MetricSample> = metrics.history().iter().cloned().collect();
        ui.columns(4, |columns| {
            metric_card(
                &mut columns[0],
                p,
                "PROCESSOR",
                format!("{:.1}%", sample.cpu_percent),
                format!("{} logical cores", metrics.cpu_count()),
                Some(sample.cpu_percent),
                p.accent,
                &history,
                |item| item.cpu_percent,
            );
            let memory_percent = percent(sample.memory_used, sample.memory_total);
            metric_card(
                &mut columns[1],
                p,
                "MEMORY",
                format!("{memory_percent:.1}%"),
                format!(
                    "{} / {}",
                    format_bytes(sample.memory_used),
                    format_bytes(sample.memory_total)
                ),
                Some(memory_percent),
                p.purple,
                &history,
                |item| percent(item.memory_used, item.memory_total),
            );
            metric_card(
                &mut columns[2],
                p,
                "DISK I/O",
                format_rate(
                    sample
                        .disk_read_bytes
                        .saturating_add(sample.disk_write_bytes),
                ),
                format!(
                    "Read {} · Write {}",
                    format_rate(sample.disk_read_bytes),
                    format_rate(sample.disk_write_bytes)
                ),
                None,
                p.orange,
                &history,
                |item| (item.disk_read_bytes + item.disk_write_bytes) as f32,
            );
            metric_card(
                &mut columns[3],
                p,
                "NETWORK",
                format_rate(
                    sample
                        .network_received_bytes
                        .saturating_add(sample.network_transmitted_bytes),
                ),
                format!(
                    "In {} · Out {}",
                    format_rate(sample.network_received_bytes),
                    format_rate(sample.network_transmitted_bytes)
                ),
                None,
                p.green,
                &history,
                |item| (item.network_received_bytes + item.network_transmitted_bytes) as f32,
            );
        });

        ui.add_space(15.0);
        let mut top_mem: Vec<&ProcessInfo> = metrics.processes().iter().collect();
        top_mem.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));

        ui.columns(2, |columns| {
            panel(&mut columns[0], p, |ui| {
                section_title(ui, p, "Top processes", "CPU");
                ui.add_space(9.0);
                for process in metrics.processes().iter().take(6) {
                    if process_summary(ui, p, process, true) {
                        self.selected_pid = Some(process.pid);
                        self.page = Page::Processes;
                    }
                }
                ui.add_space(4.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new("View all processes →").color(p.accent))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    self.page = Page::Processes;
                }
            });
            panel(&mut columns[1], p, |ui| {
                section_title(ui, p, "Top memory", "RAM");
                ui.add_space(9.0);
                for process in top_mem.iter().take(6) {
                    if process_summary(ui, p, process, false) {
                        self.selected_pid = Some(process.pid);
                        self.page = Page::Processes;
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                section_title(ui, p, "System information", "DEVICE");
                ui.add_space(8.0);
                info_row(ui, p, "Hostname", metrics.host_name());
                info_row(ui, p, "Operating system", metrics.os_name());
                info_row(ui, p, "Kernel", metrics.kernel_version());
                info_row(ui, p, "Processor", metrics.cpu_brand());
                info_row(ui, p, "Uptime", &format_duration(metrics.uptime_seconds()));
                info_row(
                    ui,
                    p,
                    "Swap",
                    &format!(
                        "{} / {}",
                        format_bytes(metrics.swap_used()),
                        format_bytes(metrics.swap_total())
                    ),
                );
            });
        });
    }

    fn processes_page(&mut self, ui: &mut egui::Ui, metrics: &Metrics, p: &ThemePalette) {
        self.page_header(
            ui,
            metrics,
            p,
            "Processes",
            "Inspect running applications and system processes",
        );
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Search by process name or PID")
                    .desired_width(300.0),
            );
            ui.label(
                RichText::new(format!("{} running", metrics.process_count()))
                    .size(11.0)
                    .color(p.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        self.selected_pid.is_some(),
                        egui::Button::new(RichText::new("End task").color(p.red))
                            .fill(p.panel_alt)
                            .stroke(Stroke::new(1.0_f32, p.border)),
                    )
                    .clicked()
                {
                    self.confirm_terminate = self
                        .selected_pid
                        .and_then(|pid| metrics.processes().iter().find(|proc| proc.pid == pid))
                        .cloned();
                }
            });
        });
        ui.add_space(9.0);

        panel(ui, p, |ui| {
            if let Some(clicked_col) =
                process_table_header(ui, p, self.sort_column, self.sort_ascending)
            {
                if self.sort_column == clicked_col {
                    self.sort_ascending = !self.sort_ascending;
                } else {
                    self.sort_column = clicked_col;
                    self.sort_ascending = matches!(clicked_col, SortColumn::Name | SortColumn::Pid);
                }
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let search = self.search.trim().to_lowercase();
                    let mut rows: Vec<ProcessInfo> = metrics
                        .processes()
                        .iter()
                        .filter(|process| {
                            search.is_empty()
                                || process.name.to_lowercase().contains(&search)
                                || process.pid.to_string().contains(&search)
                        })
                        .cloned()
                        .collect();

                    rows.sort_by(|a, b| {
                        let ord = match self.sort_column {
                            SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                            SortColumn::Pid => a.pid.cmp(&b.pid),
                            SortColumn::Cpu => a
                                .cpu_percent
                                .partial_cmp(&b.cpu_percent)
                                .unwrap_or(std::cmp::Ordering::Equal),
                            SortColumn::Memory => a.memory_bytes.cmp(&b.memory_bytes),
                            SortColumn::Status => a.status.cmp(&b.status),
                        };
                        if self.sort_ascending { ord } else { ord.reverse() }
                    });

                    for (row_idx, process) in rows.into_iter().enumerate() {
                        let selected = self.selected_pid == Some(process.pid);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 30.0),
                            egui::Sense::click(),
                        );
                        let fill = if selected {
                            p.panel_alt
                        } else if response.hovered() {
                            Color32::from_rgba_unmultiplied(
                                p.accent.r(),
                                p.accent.g(),
                                p.accent.b(),
                                20,
                            )
                        } else if row_idx % 2 == 1 {
                            Color32::from_rgba_unmultiplied(
                                p.panel_alt.r(),
                                p.panel_alt.g(),
                                p.panel_alt.b(),
                                80,
                            )
                        } else {
                            Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(rect, 4.0, fill);
                        if selected {
                            ui.painter().rect_stroke(
                                rect,
                                4.0,
                                Stroke::new(1.0_f32, p.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let inner = rect.shrink2(Vec2::new(7.0, 0.0));
                        let col = inner.width() / 5.0;
                        ui.painter().text(
                            egui::pos2(inner.left(), inner.center().y),
                            egui::Align2::LEFT_CENTER,
                            truncate(&process.name, 32),
                            egui::FontId::proportional(11.0),
                            if selected { p.strong_text } else { p.text },
                        );
                        for (index, value) in [
                            process.pid.to_string(),
                            format!("{:.1}%", process.cpu_percent),
                            format_bytes(process.memory_bytes),
                            process.status.clone(),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let pos = egui::pos2(
                                inner.left() + col * (index + 1) as f32,
                                inner.center().y,
                            );
                            ui.painter().text(
                                pos,
                                egui::Align2::LEFT_CENTER,
                                value,
                                egui::FontId::proportional(11.0),
                                if index == 1 { p.accent } else { p.muted },
                            );
                        }
                        if response.clicked() {
                            self.selected_pid = Some(process.pid);
                        }
                    }
                });
        });

        if let Some(pid) = self.selected_pid {
            if let Some(process) = metrics.processes().iter().find(|proc| proc.pid == pid) {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "Selected: {}  ·  PID {}  ·  Parent PID {}  ·  Virtual memory {}  ·  {}",
                        process.name,
                        process.pid,
                        process
                            .parent_pid
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "—".into()),
                        format_bytes(process.virtual_memory_bytes),
                        process
                            .executable
                            .as_deref()
                            .unwrap_or("Executable path unavailable")
                    ))
                    .size(10.0)
                    .color(p.muted),
                );
            } else {
                self.selected_pid = None;
            }
        }
    }

    fn performance_page(&mut self, ui: &mut egui::Ui, metrics: &Metrics, p: &ThemePalette) {
        self.page_header(
            ui,
            metrics,
            p,
            "Performance",
            "Recent resource utilization · samples every second",
        );
        ui.add_space(14.0);
        let history: Vec<MetricSample> = metrics.history().iter().cloned().collect();
        let cpu: Vec<f32> = history.iter().map(|sample| sample.cpu_percent).collect();
        let memory: Vec<f32> = history
            .iter()
            .map(|sample| percent(sample.memory_used, sample.memory_total))
            .collect();
        let disk: Vec<f32> = history
            .iter()
            .map(|sample| (sample.disk_read_bytes + sample.disk_write_bytes) as f32)
            .collect();
        let network: Vec<f32> = history
            .iter()
            .map(|sample| (sample.network_received_bytes + sample.network_transmitted_bytes) as f32)
            .collect();

        ui.columns(2, |columns| {
            chart_card(
                &mut columns[0],
                p,
                "CPU utilization",
                format!("{:.1}%", metrics.latest().cpu_percent),
                &cpu,
                p.accent,
                Some(100.0),
            );
            chart_card(
                &mut columns[1],
                p,
                "Memory utilization",
                format!(
                    "{:.1}%",
                    percent(metrics.latest().memory_used, metrics.latest().memory_total)
                ),
                &memory,
                p.purple,
                Some(100.0),
            );
            chart_card(
                &mut columns[0],
                p,
                "Disk I/O",
                format_rate(
                    metrics
                        .latest()
                        .disk_read_bytes
                        .saturating_add(metrics.latest().disk_write_bytes),
                ),
                &disk,
                p.orange,
                None,
            );
            chart_card(
                &mut columns[1],
                p,
                "Network throughput",
                format_rate(
                    metrics
                        .latest()
                        .network_received_bytes
                        .saturating_add(metrics.latest().network_transmitted_bytes),
                ),
                &network,
                p.green,
                None,
            );
        });

        ui.add_space(10.0);
        panel(ui, p, |ui| {
            section_title(
                ui,
                p,
                "Per-core CPU",
                &format!("{} logical cores", metrics.cpu_count()),
            );
            ui.add_space(10.0);
            let per_core = &metrics.latest().per_core;
            let columns = 8usize.min(per_core.len().max(1));
            egui::Grid::new("cpu_core_grid")
                .num_columns(columns)
                .spacing([12.0, 9.0])
                .show(ui, |ui| {
                    for (index, usage) in per_core.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!("CPU {}", index + 1))
                                    .size(10.0)
                                    .color(p.muted),
                            );
                            progress_bar(ui, p, *usage, p.accent);
                            ui.label(
                                RichText::new(format!("{usage:.0}%"))
                                    .size(10.0)
                                    .color(p.text)
                                    .monospace(),
                            );
                        });
                        if (index + 1) % columns == 0 {
                            ui.end_row();
                        }
                    }
                });
        });
    }

    fn settings_page(
        &mut self,
        ui: &mut egui::Ui,
        context: &egui::Context,
        metrics: &Metrics,
        p: &ThemePalette,
    ) {
        self.page_header(
            ui,
            metrics,
            p,
            "Settings",
            "Configure the system monitor and taskbar companion",
        );
        ui.add_space(14.0);
        let preview_metrics = build_overlay_metrics(metrics);
        let preview_settings = self.settings.clone();

        if let Some(error) = &self.settings_error {
            ui.colored_label(p.red, error);
            ui.add_space(8.0);
        }

        let prev_startup = self.settings.start_with_windows;
        let prev_theme = self.settings.theme;

        let changed = panel(ui, p, |ui| {
            ui.label(
                RichText::new("Application & Startup")
                    .size(14.0)
                    .color(p.strong_text)
                    .strong(),
            );
            ui.add_space(6.0);
            let mut changed = ui
                .checkbox(
                    &mut self.settings.minimize_to_tray,
                    "Minimize to system tray on close or minimize",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut self.settings.start_with_windows,
                    "Start with Windows (minimized to tray)",
                )
                .changed();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Theme").size(11.0).color(p.text));
                egui::ComboBox::from_id_salt("app_theme")
                    .selected_text(self.settings.theme.label())
                    .show_ui(ui, |ui| {
                        for mode in [ThemeMode::Dark, ThemeMode::Light] {
                            changed |= ui
                                .selectable_value(&mut self.settings.theme, mode, mode.label())
                                .changed();
                        }
                    });
            });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(10.0);

            ui.label(
                RichText::new("System Monitor Bar")
                    .size(14.0)
                    .color(p.strong_text)
                    .strong(),
            );
            ui.label(
                RichText::new("A compact, click-through overlay with CPU core activity, RAM history, and live network speed.")
                    .size(11.0)
                    .color(p.muted),
            );
            ui.add_space(10.0);

            changed |= ui
                .checkbox(&mut self.settings.overlay_enabled, "Enable taskbar monitor")
                .changed();
            ui.add_space(5.0);
            ui.label(
                RichText::new("Show in the overlay")
                    .size(10.0)
                    .color(p.muted)
                    .strong(),
            );
            ui.horizontal(|ui| {
                changed |= ui.checkbox(&mut self.settings.show_cpu, "CPU cores").changed();
                changed |= ui.checkbox(&mut self.settings.show_ram, "RAM graph").changed();
                changed |= ui.checkbox(&mut self.settings.show_network, "Network").changed();
            });
            ui.add_space(7.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Overlay position").size(11.0).color(p.text));
                egui::ComboBox::from_id_salt("overlay_position")
                    .selected_text(self.settings.overlay_position.label())
                    .show_ui(ui, |ui| {
                        for position in [
                            OverlayPosition::TaskbarBottom,
                            OverlayPosition::TaskbarTop,
                            OverlayPosition::TopLeft,
                            OverlayPosition::TopRight,
                        ] {
                            changed |= ui
                                .selectable_value(
                                    &mut self.settings.overlay_position,
                                    position,
                                    position.label(),
                                )
                                .changed();
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Right offset").size(11.0).color(p.text));
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.settings.right_offset)
                            .range(0..=1200)
                            .suffix(" px"),
                    )
                    .changed();
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Update interval").size(11.0).color(p.text));
                egui::ComboBox::from_id_salt("overlay_interval")
                    .selected_text(format!("{} ms", self.settings.update_interval_ms))
                    .show_ui(ui, |ui| {
                        for interval in [500, 1000, 2000] {
                            changed |= ui
                                .selectable_value(
                                    &mut self.settings.update_interval_ms,
                                    interval,
                                    format!(
                                        "{} ms{}",
                                        interval,
                                        if interval == 1000 { " (standard)" } else { "" }
                                    ),
                                )
                                .changed();
                        }
                    });
            });

            ui.add_space(10.0);
            ui.label(
                RichText::new("Live preview")
                    .size(10.0)
                    .color(p.muted)
                    .strong(),
            );
            egui::Frame::new()
                .fill(Color32::from_rgb(35, 40, 50))
                .corner_radius(5)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    render_taskbar_contents(ui, &preview_metrics, &preview_settings);
                });
            changed
        })
        .inner;

        if self.settings.theme != prev_theme {
            configure_style(context, self.settings.theme);
        }
        if self.settings.start_with_windows != prev_startup {
            if let Err(error) = crate::win_taskbar::set_start_with_windows(self.settings.start_with_windows) {
                self.settings.start_with_windows = prev_startup;
                self.settings_error = Some(error);
            }
        }
        if changed {
            self.save_settings();
        }
    }

    fn page_header(
        &self,
        ui: &mut egui::Ui,
        metrics: &Metrics,
        p: &ThemePalette,
        title: &str,
        subtitle: &str,
    ) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(22.0).color(p.strong_text).strong());
                ui.label(RichText::new(subtitle).size(11.0).color(p.muted));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "Updated just now · {} processes",
                        metrics.process_count()
                    ))
                    .size(10.0)
                    .color(p.muted),
                );
            });
        });
    }

    fn status_bar(&self, context: &egui::Context, metrics: &Metrics) {
        let p = self.palette();
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(24.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(10, 2))
                    .stroke(Stroke::new(1.0_f32, p.border)),
            )
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(p.green, "●");
                    ui.label(RichText::new(self.page_label()).size(10.0).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(chrono_like_clock())
                                .size(9.0)
                                .color(p.muted)
                                .monospace(),
                        );
                        ui.label(
                            RichText::new(format!(
                                "RAM {:.0}%",
                                percent(
                                    metrics.latest().memory_used,
                                    metrics.latest().memory_total
                                )
                            ))
                            .size(9.0)
                            .color(p.muted),
                        );
                        ui.label(
                            RichText::new(format!("CPU {:.0}%", metrics.latest().cpu_percent))
                                .size(9.0)
                                .color(p.accent),
                        );
                        ui.label(
                            RichText::new(format!("{} procs", metrics.process_count()))
                                .size(9.0)
                                .color(p.muted),
                        );
                    });
                });
            });
    }

    fn page_label(&self) -> &'static str {
        match self.page {
            Page::Overview => "Dashboard",
            Page::Processes => "Processes",
            Page::Performance => "Performance",
            Page::Settings => "Settings",
        }
    }

    fn show_taskbar_overlay(&self, context: &egui::Context, metrics: &Metrics) {
        #[cfg(windows)]
        {
            let _ = (context, metrics);
        }

        #[cfg(not(windows))]
        {
            if !self.settings.overlay_enabled {
                return;
            }
            let settings = self.settings.clone();
            let overlay = build_overlay_metrics(metrics);
            let monitor_size = context
                .input(|input| input.viewport().monitor_size)
                .unwrap_or(Vec2::new(1920.0, 1080.0));
            let width = overlay_width(&settings, overlay.cpu_cores.len());
            let position = overlay_position(&settings, monitor_size, width);
            let viewport = egui::ViewportBuilder::default()
                .with_title("System Monitor")
                .with_inner_size([width, OVERLAY_HEIGHT])
                .with_min_inner_size([width, OVERLAY_HEIGHT])
                .with_max_inner_size([width, OVERLAY_HEIGHT])
                .with_position(position)
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_mouse_passthrough(true)
                .with_taskbar(false)
                .with_active(false)
                .with_resizable(false);

            context.show_viewport_deferred(
                egui::ViewportId::from_hash_of(OVERLAY_ID),
                viewport,
                move |overlay_context, _class| {
                    if overlay_context.input(|input| input.viewport().close_requested()) {
                        overlay_context.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(
                        overlay_context,
                        |ui| {
                            render_taskbar_contents(ui, &overlay, &settings);
                        },
                    );
                    overlay_context.request_repaint_after(Duration::from_millis(100));
                },
            );
        }
    }

    fn save_settings(&mut self) {
        if let Ok(mut shared) = self.shared_settings.lock() {
            *shared = self.settings.clone();
        }
        match self.settings.save() {
            Ok(()) => self.settings_error = None,
            Err(error) => self.settings_error = Some(error),
        }
    }

    fn handle_tray_actions(&mut self, context: &egui::Context) -> bool {
        let mut restored = false;
        while let Some(action) = self.tray.try_recv() {
            match action {
                TrayAction::Show => {
                    self.tray_hidden = false;
                    restored = true;
                    self.quit_requested.store(false, Ordering::Release);
                    context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    context.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayAction::Hide => {
                    self.tray_hidden = true;
                    context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                TrayAction::Quit => {
                    self.quit_requested.store(true, Ordering::Release);
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        restored
    }

    fn confirmation_dialog(&mut self, context: &egui::Context, metrics: &Metrics) {
        let Some(process) = self.confirm_terminate.clone() else {
            return;
        };
        let p = self.palette();
        egui::Window::new("End process?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(context, |ui| {
                ui.set_width(310.0);
                ui.label(format!(
                    "Terminate {} (PID {})? Unsaved work in this process may be lost.",
                    process.name, process.pid
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm_terminate = None;
                    }
                    if ui.button(RichText::new("End process").color(p.red)).clicked() {
                        match metrics.terminate_process(process.pid) {
                            Ok(()) => self.show_notice(format!(
                                "Termination requested for {}.",
                                process.name
                            )),
                            Err(error) => self.show_notice(error),
                        }
                        self.confirm_terminate = None;
                    }
                });
            });
    }

    fn show_notice(&mut self, message: String) {
        self.notice = Some((message, Instant::now()));
    }
}

impl eframe::App for SystemMonitorApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        let restored = self.handle_tray_actions(context);

        let close_requested = context.input(|input| input.viewport().close_requested());
        let minimized = context.input(|input| input.viewport().minimized.unwrap_or(false));
        if self.settings.minimize_to_tray
            && !self.quit_requested.load(Ordering::Acquire)
            && !self.tray_hidden
            && !restored
            && (close_requested || minimized)
        {
            if close_requested {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            self.tray_hidden = true;
            context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }

        let metrics_arc = Arc::clone(&self.metrics);
        if let Ok(metrics) = metrics_arc.lock() {
            self.side_bar(context, &metrics);
            self.status_bar(context, &metrics);
            self.content(context, &metrics);
            self.confirmation_dialog(context, &metrics);
            self.show_taskbar_overlay(context, &metrics);
        }

        let p = self.palette();
        if let Some((message, created)) = &self.notice {
            if created.elapsed() < Duration::from_secs(5) {
                egui::Area::new(egui::Id::new("notice"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -16.0))
                    .show(context, |ui| {
                        egui::Frame::new()
                            .fill(p.panel_alt)
                            .corner_radius(6)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.label(RichText::new(message).size(11.0).color(p.text));
                            });
                    });
            } else {
                self.notice = None;
            }
        }
        context.request_repaint_after(Duration::from_millis(250));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

#[derive(Clone, Default)]
struct OverlayMetrics {
    cpu_cores: Vec<f32>,
    ram_percent: f32,
    ram_history: Vec<f32>,
    network_received: u64,
    network_transmitted: u64,
}

fn build_overlay_metrics(metrics: &Metrics) -> OverlayMetrics {
    let latest = metrics.latest();
    OverlayMetrics {
        cpu_cores: latest.per_core.clone(),
        ram_percent: percent(latest.memory_used, latest.memory_total),
        ram_history: metrics
            .history()
            .iter()
            .map(|sample| percent(sample.memory_used, sample.memory_total))
            .collect(),
        network_received: latest.network_received_bytes,
        network_transmitted: latest.network_transmitted_bytes,
    }
}

fn telemetry_line(ui: &mut egui::Ui, label: &str, value: &str, p: &ThemePalette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.0).color(p.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(10.0).color(p.text).monospace());
        });
    });
}

fn draw_icon_at(painter: &egui::Painter, rect: egui::Rect, icon: UiIcon, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    let center = rect.center();
    let left = rect.left() + 2.0;
    let right = rect.right() - 2.0;
    let top = rect.top() + 2.0;
    let bottom = rect.bottom() - 2.0;
    match icon {
        UiIcon::Dashboard => {
            for (x, y) in [
                (left, top),
                (center.x + 1.0, top),
                (left, center.y + 1.0),
                (center.x + 1.0, center.y + 1.0),
            ] {
                painter.rect_stroke(
                    egui::Rect::from_min_size(egui::pos2(x, y), Vec2::splat(4.5)),
                    1.0,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }
        UiIcon::Processes => {
            for y in [top + 1.0, center.y, bottom - 1.0] {
                painter.circle_filled(egui::pos2(left + 1.0, y), 1.0, color);
                painter.line_segment([egui::pos2(left + 5.0, y), egui::pos2(right, y)], stroke);
            }
        }
        UiIcon::Performance => {
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(left, bottom),
                    egui::pos2(left + 3.0, center.y + 1.0),
                    egui::pos2(center.x, center.y + 3.0),
                    egui::pos2(center.x + 2.0, top + 2.0),
                    egui::pos2(right, top),
                ],
                stroke,
            ));
        }
        UiIcon::Settings => {
            painter.circle_stroke(center, 5.0, stroke);
            painter.circle_stroke(center, 1.8, stroke);
            for (from, to) in [
                (egui::pos2(center.x, top), egui::pos2(center.x, top + 2.0)),
                (
                    egui::pos2(center.x, bottom - 2.0),
                    egui::pos2(center.x, bottom),
                ),
                (egui::pos2(left, center.y), egui::pos2(left + 2.0, center.y)),
                (
                    egui::pos2(right - 2.0, center.y),
                    egui::pos2(right, center.y),
                ),
            ] {
                painter.line_segment([from, to], stroke);
            }
        }
    }
}

fn overlay_width(settings: &AppSettings, core_count: usize) -> f32 {
    let enabled_sections = [settings.show_cpu, settings.show_ram, settings.show_network]
        .into_iter()
        .filter(|enabled| *enabled)
        .count();
    let cpu_width = if settings.show_cpu {
        cpu_bars_width(core_count)
    } else {
        0.0
    };
    OVERLAY_HORIZONTAL_PADDING * 2.0
        + cpu_width
        + if settings.show_ram {
            RAM_SPARKLINE_WIDTH
        } else {
            0.0
        }
        + if settings.show_network {
            NETWORK_RATES_WIDTH
        } else {
            0.0
        }
        + enabled_sections.saturating_sub(1) as f32 * OVERLAY_SECTION_GAP
}

fn overlay_position(settings: &AppSettings, monitor_size: Vec2, overlay_width: f32) -> [f32; 2] {
    let offset = settings.right_offset as f32;
    let x = match settings.overlay_position {
        OverlayPosition::TopLeft => 16.0,
        OverlayPosition::TaskbarBottom
        | OverlayPosition::TaskbarTop
        | OverlayPosition::TopRight => (monitor_size.x - overlay_width - offset).max(0.0),
    };
    let y = match settings.overlay_position {
        OverlayPosition::TaskbarBottom => (monitor_size.y - OVERLAY_HEIGHT).max(0.0),
        OverlayPosition::TaskbarTop | OverlayPosition::TopLeft | OverlayPosition::TopRight => 16.0,
    };
    [x, y]
}

fn cpu_bars_width(core_count: usize) -> f32 {
    let bar_width = if core_count > 32 {
        3.0
    } else if core_count > 16 {
        4.0
    } else if core_count > 8 {
        5.0
    } else {
        6.0
    };
    let gap = 1.5;
    (core_count.max(1) as f32 * (bar_width + gap) - gap).max(bar_width)
}

fn render_taskbar_contents(ui: &mut egui::Ui, metrics: &OverlayMetrics, settings: &AppSettings) {
    ui.allocate_ui_with_layout(
        ui.available_size(),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(OVERLAY_SECTION_GAP, 0.0);
            ui.add_space(OVERLAY_HORIZONTAL_PADDING);
            if settings.show_cpu {
                draw_cpu_bars(ui, &metrics.cpu_cores);
            }
            if settings.show_ram {
                draw_ram_sparkline(ui, metrics.ram_percent, &metrics.ram_history);
            }
            if settings.show_network {
                draw_network_rates(ui, metrics.network_transmitted, metrics.network_received);
            }
            ui.add_space(OVERLAY_HORIZONTAL_PADDING);
        },
    );
}

fn draw_cpu_bars(ui: &mut egui::Ui, cores: &[f32]) {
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
    let width = cpu_bars_width(cores.len());
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, OVERLAY_CONTENT_HEIGHT),
        egui::Sense::hover(),
    );
    for (index, usage) in cores.iter().enumerate() {
        let left = rect.left() + index as f32 * (bar_width + gap);
        let background = egui::Rect::from_min_size(
            egui::pos2(left, rect.top()),
            Vec2::new(bar_width, rect.height()),
        );
        ui.painter().rect_filled(
            background,
            1.0,
            Color32::from_rgba_unmultiplied(70, 80, 95, 105),
        );
        let clamped = usage.clamp(4.0, 100.0);
        let height = rect.height() * clamped / 100.0;
        let color = if *usage >= 90.0 {
            Color32::from_rgb(220, 38, 38)
        } else if *usage >= 70.0 {
            Color32::from_rgb(217, 119, 6)
        } else if *usage >= 40.0 {
            Color32::from_rgb(59, 130, 246)
        } else {
            Color32::from_rgb(22, 163, 74)
        };
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(left, rect.bottom() - height),
                Vec2::new(bar_width, height),
            ),
            1.0,
            color,
        );
    }
}

fn draw_ram_sparkline(ui: &mut egui::Ui, current: f32, history: &[f32]) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(RAM_SPARKLINE_WIDTH, OVERLAY_CONTENT_HEIGHT),
        egui::Sense::hover(),
    );
    let values: Vec<f32> = if history.is_empty() {
        vec![current]
    } else {
        history
            .iter()
            .rev()
            .take(16)
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    };
    if values.is_empty() {
        return;
    }
    let points: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = rect.left()
                + rect.width() * index as f32 / values.len().saturating_sub(1).max(1) as f32;
            let y = rect.bottom() - (value.clamp(4.0, 100.0) / 100.0) * (rect.height() - 2.0) - 1.0;
            egui::pos2(x, y)
        })
        .collect();
    for point in &points {
        ui.painter().line_segment(
            [*point, egui::pos2(point.x, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(59, 130, 246, 48)),
        );
    }
    if points.len() > 1 {
        ui.painter().add(egui::Shape::line(
            points,
            Stroke::new(1.5_f32, Color32::from_rgb(59, 130, 246)),
        ));
    }
}

fn draw_network_rates(ui: &mut egui::Ui, upload: u64, download: u64) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(NETWORK_RATES_WIDTH, OVERLAY_CONTENT_HEIGHT),
        egui::Sense::hover(),
    );
    let font = egui::FontId::monospace(12.0);
    let row_offset = 7.5;
    ui.painter().text(
        egui::pos2(rect.left(), rect.center().y - row_offset),
        egui::Align2::LEFT_CENTER,
        format!("↑ {}", format_network_speed(upload)),
        font.clone(),
        Color32::from_rgb(245, 158, 11),
    );
    ui.painter().text(
        egui::pos2(rect.left(), rect.center().y + row_offset),
        egui::Align2::LEFT_CENTER,
        format!("↓ {}", format_network_speed(download)),
        font,
        Color32::from_rgb(96, 165, 250),
    );
}

fn format_network_speed(bytes_per_second: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes = bytes_per_second as f64;
    if bytes < KB {
        format!("{bytes_per_second} B/s")
    } else if bytes < MB {
        format_rate_unit(bytes / KB, "KB/s")
    } else if bytes < GB {
        format_rate_unit(bytes / MB, "MB/s")
    } else {
        format_rate_unit(bytes / GB, "GB/s")
    }
}

fn format_rate_unit(value: f64, unit: &str) -> String {
    let precision = if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    };
    format!("{:.*} {unit}", precision, value)
}

fn configure_style(context: &egui::Context, mode: ThemeMode) {
    let p = ThemePalette::for_mode(mode);
    let mut style = (*context.style()).clone();
    style.visuals = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => egui::Visuals::light(),
    };
    style.visuals.panel_fill = p.bg;
    style.visuals.window_fill = p.panel;
    style.visuals.extreme_bg_color = p.chart_bg;
    style.visuals.widgets.noninteractive.bg_fill = p.panel;
    style.visuals.widgets.inactive.bg_fill = p.panel_alt;
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgba_unmultiplied(
        p.accent.r(),
        p.accent.g(),
        p.accent.b(),
        36,
    );
    style.visuals.widgets.active.bg_fill = Color32::from_rgba_unmultiplied(
        p.accent.r(),
        p.accent.g(),
        p.accent.b(),
        64,
    );
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    style.visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
        p.accent.r(),
        p.accent.g(),
        p.accent.b(),
        72,
    );
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    context.set_style(style);
}

#[cfg(test)]
mod tests {
    use super::{overlay_position, overlay_width, AppSettings, OverlayPosition, Vec2};

    #[test]
    fn taskbar_overlay_uses_edge_and_right_offset() {
        let settings = AppSettings {
            overlay_position: OverlayPosition::TaskbarBottom,
            right_offset: 240,
            ..AppSettings::default()
        };
        assert_eq!(
            overlay_position(&settings, Vec2::new(1920.0, 1080.0), 260.0),
            [1420.0, 1040.0]
        );
    }

    #[test]
    fn overlay_width_tracks_enabled_sections() {
        let settings = AppSettings {
            show_cpu: false,
            show_ram: false,
            show_network: true,
            ..AppSettings::default()
        };
        assert_eq!(overlay_width(&settings, 8), 104.0);
    }

    #[test]
    fn overlay_width_matches_rendered_section_sizes_and_gaps() {
        assert_eq!(overlay_width(&AppSettings::default(), 8), 218.5);
    }
}

fn panel<R>(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(p.panel)
        .corner_radius(7)
        .stroke(Stroke::new(1.0_f32, p.border))
        .inner_margin(13.0)
        .show(ui, content)
}

fn metric_card(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    title: &str,
    value: String,
    subtitle: String,
    percent_value: Option<f32>,
    color: Color32,
    history: &[MetricSample],
    value_for_sample: impl Fn(&MetricSample) -> f32,
) {
    panel(ui, p, |ui| {
        ui.label(RichText::new(title).size(10.0).color(p.muted).strong());
        ui.add_space(4.0);
        ui.label(
            RichText::new(value)
                .size(20.0)
                .color(p.strong_text)
                .strong()
                .monospace(),
        );
        ui.label(RichText::new(subtitle).size(9.0).color(p.muted));
        ui.add_space(4.0);
        let values: Vec<f32> = history.iter().map(value_for_sample).collect();
        draw_chart(
            ui,
            p,
            &values,
            color,
            if title == "PROCESSOR" || title == "MEMORY" {
                Some(100.0)
            } else {
                None
            },
            38.0,
            false,
        );
        if let Some(pct) = percent_value {
            ui.add_space(4.0);
            progress_bar(ui, p, pct, color);
        }
    });
}

fn chart_card(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    title: &str,
    value: String,
    values: &[f32],
    color: Color32,
    max_value: Option<f32>,
) {
    panel(ui, p, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(11.0).color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(value)
                        .size(16.0)
                        .color(p.strong_text)
                        .strong()
                        .monospace(),
                );
            });
        });
        ui.add_space(8.0);
        draw_chart(ui, p, values, color, max_value, 128.0, true);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("120 seconds ago").size(9.0).color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("NOW").size(9.0).color(p.muted));
            });
        });
    });
}

fn draw_chart(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    values: &[f32],
    color: Color32,
    max_value: Option<f32>,
    height: f32,
    show_grid: bool,
) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(rect, 4.0, p.chart_bg);

    if show_grid {
        let grid_color = Color32::from_rgba_unmultiplied(p.border.r(), p.border.g(), p.border.b(), 140);
        for frac in [0.25_f32, 0.5, 0.75] {
            let y = rect.top() + rect.height() * frac;
            ui.painter().line_segment(
                [egui::pos2(rect.left() + 2.0, y), egui::pos2(rect.right() - 2.0, y)],
                Stroke::new(1.0_f32, grid_color),
            );
        }
    }

    if values.len() < 2 {
        return;
    }

    let max = max_value.unwrap_or_else(|| {
        values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .fold(1.0_f32, f32::max)
            .max(1.0)
    });
    let points: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = rect.left() + rect.width() * index as f32 / (values.len() - 1) as f32;
            let normalized = (value / max).clamp(0.0, 1.0);
            let y = rect.bottom() - normalized * (rect.height() - 5.0) - 2.5;
            egui::pos2(x, y)
        })
        .collect();

    let fill_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34);
    for pair in points.windows(2) {
        let mut mesh = egui::Mesh::default();
        let b0 = egui::pos2(pair[0].x, rect.bottom() - 1.0);
        let b1 = egui::pos2(pair[1].x, rect.bottom() - 1.0);
        mesh.colored_vertex(pair[0], fill_color);
        mesh.colored_vertex(pair[1], fill_color);
        mesh.colored_vertex(b1, Color32::TRANSPARENT);
        mesh.colored_vertex(b0, Color32::TRANSPARENT);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    }

    for pair in points.windows(2) {
        ui.painter()
            .line_segment([pair[0], pair[1]], Stroke::new(1.8_f32, color));
    }
}

fn process_table_header(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    sort_column: SortColumn,
    sort_ascending: bool,
) -> Option<SortColumn> {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), egui::Sense::click());
    let col = rect.width() / 5.0;
    let columns = [
        (SortColumn::Name, "PROCESS", rect.left() + 7.0),
        (SortColumn::Pid, "PID", rect.left() + col),
        (SortColumn::Cpu, "CPU", rect.left() + col * 2.0),
        (SortColumn::Memory, "MEMORY", rect.left() + col * 3.0),
        (SortColumn::Status, "STATUS", rect.left() + col * 4.0),
    ];

    let mut clicked = None;
    if response.clicked() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let idx = ((pointer.x - rect.left()) / col).floor().clamp(0.0, 4.0) as usize;
            clicked = Some(columns[idx].0);
        }
    }

    for (column, label, x) in columns {
        let text = if sort_column == column {
            format!("{label} {}", if sort_ascending { "▲" } else { "▼" })
        } else {
            label.to_owned()
        };
        ui.painter().text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(9.0),
            if sort_column == column { p.accent } else { p.muted },
        );
    }
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, p.border),
    );
    clicked
}

fn process_summary(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    process: &ProcessInfo,
    show_cpu: bool,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.panel_alt);
    }
    ui.painter().text(
        egui::pos2(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        truncate(&process.name, 26),
        egui::FontId::proportional(11.0),
        p.text,
    );
    let (value, color) = if show_cpu {
        (format!("{:.1}%", process.cpu_percent), p.accent)
    } else {
        (format_bytes(process.memory_bytes), p.purple)
    };
    ui.painter().text(
        egui::pos2(rect.right() - 4.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        value,
        egui::FontId::monospace(10.0),
        color,
    );
    response.clicked()
}

fn section_title(ui: &mut egui::Ui, p: &ThemePalette, title: &str, badge: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(12.0).color(p.strong_text).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(badge).size(9.0).color(p.muted));
        });
    });
}

fn info_row(ui: &mut egui::Ui, p: &ThemePalette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.0).color(p.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(truncate(value, 38)).size(10.0).color(p.text));
        });
    });
    ui.add_space(5.0);
}

fn progress_bar(ui: &mut egui::Ui, p: &ThemePalette, value: f32, color: Color32) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, p.border);
    let fill = rect.width() * (value / 100.0).clamp(0.0, 1.0);
    if fill > 0.0 {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, Vec2::new(fill, rect.height())),
            2.0,
            color,
        );
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn format_rate(bytes: u64) -> String {
    format!("{}/s", format_bytes(bytes))
}

fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

fn percent(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64 * 100.0) as f32
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_owned()
    } else {
        format!(
            "{}…",
            value
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    }
}

fn chrono_like_clock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let seconds = now % 86_400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3_600,
        (seconds / 60) % 60,
        seconds % 60
    )
}
