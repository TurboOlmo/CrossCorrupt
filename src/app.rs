//! The egui interface. All real work happens in `core` on a background thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Color32, RichText};
use rand::RngExt;

use crate::launcher;
use crate::core::{self, CorruptSettings, Event, Input, Job, Level, Operation, ScrambleJob, TypeFilter};

const REPO_URL: &str = "https://github.com/TurboOlmo/CrossCorrupt";
const RELEASES_URL: &str = "https://github.com/TurboOlmo/CrossCorrupt/releases";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Files,
    Settings,
    Scramble,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Files,
    Folder,
}

/// "Auto change" option: before each run, add a random offset in [min, max] to a setting.
struct AutoChange {
    enabled: bool,
    min: i64,
    max: i64,
}

impl AutoChange {
    fn new(min: i64, max: i64) -> Self {
        Self { enabled: false, min, max }
    }

    fn apply(&self, value: i64, lo: i64, hi: i64) -> i64 {
        if !self.enabled {
            return value;
        }
        let (a, b) = (self.min.min(self.max), self.min.max(self.max));
        (value + rand::rng().random_range(a..=b)).clamp(lo, hi)
    }
}

struct Running {
    cancel: Arc<AtomicBool>,
    rx: Receiver<Event>,
}

pub struct App {
    tab: Tab,
    mode: Mode,
    files: Vec<PathBuf>,
    folder: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    add_suffix: bool,
    custom_name: String,

    every: u64,
    start: u64,
    auto_end: bool,
    end: u64,
    op: Operation,
    old: u8,
    new: u8,
    auto_every: AutoChange,
    auto_start: AutoChange,
    auto_old: AutoChange,
    auto_new: AutoChange,

    folder_types: String,
    folder_except: bool,
    scramble: bool,
    scramble_root: Option<PathBuf>,
    scramble_types: String,
    scramble_except: bool,
    scramble_subfolders: bool,

    log: String,
    progress: f32,
    running: Option<Running>,
    notice: Option<String>,
    show_about: bool,
    /// `None` on platforms without freedesktop launcher entries.
    launcher: Option<launcher::Status>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            tab: Tab::Files,
            mode: Mode::Files,
            files: Vec::new(),
            folder: None,
            out_dir: None,
            add_suffix: true,
            custom_name: String::new(),
            every: 50,
            start: 100,
            auto_end: true,
            end: 100,
            op: Operation::Replace,
            old: 1,
            new: 0,
            auto_every: AutoChange::new(-30, 50),
            auto_start: AutoChange::new(-50, 50),
            auto_old: AutoChange::new(-128, 128),
            auto_new: AutoChange::new(-128, 128),
            folder_types: ".exe, .png, .iso".into(),
            folder_except: false,
            scramble: false,
            scramble_root: None,
            scramble_types: ".png, .txt, .jpg".into(),
            scramble_except: false,
            scramble_subfolders: false,
            log: String::new(),
            progress: 0.0,
            running: None,
            notice: None,
            show_about: false,
            launcher: launcher::supported().then(launcher::status),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_worker();

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Files, "Files and Folders");
                ui.selectable_value(&mut self.tab, Tab::Settings, "Corruption Settings");
                ui.selectable_value(&mut self.tab, Tab::Scramble, "Folder Scramble");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("Help", |ui| {
                        if self.launcher.is_some_and(|s| s != launcher::Status::NotInstalled)
                            && ui.button("Remove from Application Launcher").clicked()
                        {
                            self.remove_from_launcher();
                        }
                        if ui.button("Check for Updates…").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES_URL));
                        }
                        if ui.button("About CrossCorrupt").clicked() {
                            self.show_about = true;
                        }
                    });
                    match self.launcher {
                        Some(launcher::Status::NotInstalled) => {
                            if ui.button("Add to Launcher").on_hover_text("Add CrossCorrupt to your application launcher / menu").clicked() {
                                self.add_to_launcher();
                            }
                        }
                        Some(launcher::Status::Outdated) => {
                            if ui
                                .button("Update Launcher Entry")
                                .on_hover_text("Your launcher entry points to a different copy of CrossCorrupt. Click to point it at this one.")
                                .clicked()
                            {
                                self.add_to_launcher();
                            }
                        }
                        _ => {}
                    }
                });
            });
            ui.add_space(2.0);
        });

        egui::Panel::bottom("run").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if self.running.is_some() {
                    if ui.button("  Stop  ").clicked() {
                        self.stop();
                    }
                } else if ui.button(RichText::new("Run Corrupt").strong()).clicked() {
                    self.start(ui.ctx());
                }
                ui.add(egui::ProgressBar::new(self.progress).show_percentage());
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let idle = self.running.is_none();
            if self.tab == Tab::Files {
                ui.add_enabled_ui(idle, |ui| self.files_tab(ui));
                self.log_view(ui);
            } else {
                // These tabs can be taller than a small window.
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add_enabled_ui(idle, |ui| match self.tab {
                        Tab::Settings => self.settings_tab(ui),
                        _ => self.scramble_tab(ui),
                    });
                });
            }
        });

        if self.show_about {
            self.about_box(ui.ctx());
        }

        if let Some(msg) = &self.notice {
            let mut close = false;
            egui::Modal::new(egui::Id::unique("crosscorrupt-notice")).show(ui.ctx(), |ui| {
                ui.set_max_width(380.0);
                ui.label(msg);
                ui.add_space(8.0);
                close = ui.button("OK").clicked();
            });
            if close {
                self.notice = None;
            }
        }
    }
}

impl App {
    fn add_to_launcher(&mut self) {
        match launcher::install() {
            Ok(path) => {
                self.log(Level::Info, &format!("Added launcher entry {}", path.display()));
                self.notice = Some(
                    "CrossCorrupt is now in your application launcher. It may take a few seconds to show up.\n\n\
                     If you move this program later, use \"Update Launcher Entry\" to fix the shortcut."
                        .into(),
                );
            }
            Err(e) => {
                self.log(Level::Error, &e);
                self.notice = Some(e);
            }
        }
        self.launcher = Some(launcher::status());
    }

    fn remove_from_launcher(&mut self) {
        match launcher::uninstall() {
            Ok(()) => {
                self.log(Level::Info, "Removed launcher entry");
                self.notice = Some("CrossCorrupt was removed from your application launcher.".into());
            }
            Err(e) => {
                self.log(Level::Error, &e);
                self.notice = Some(e);
            }
        }
        self.launcher = Some(launcher::status());
    }

    fn about_box(&mut self, ctx: &egui::Context) {
        let mut close = false;
        egui::Modal::new(egui::Id::unique("crosscorrupt-about")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.vertical_centered(|ui| {
                ui.heading("CrossCorrupt");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.add_space(6.0);
                ui.label("Cross-platform file and folder corrupting tool.");
                ui.add_space(6.0);
                ui.label("Originally created by Ravbug & Broshan (C# / Eto.Forms).");
                ui.label("Rust rewrite by TurboOlmo.");
                ui.add_space(4.0);
                ui.label(
                    "AI disclosure: the code for this version was written by Claude, an AI model made by \
                     Anthropic, at TurboOlmo's direction.",
                );
                ui.add_space(6.0);
                ui.hyperlink_to("Source code and releases", REPO_URL);
                ui.hyperlink_to("Original project", "https://github.com/Ravbug/CrossCorrupt");
                ui.add_space(4.0);
                ui.label(RichText::new("Licensed under the Commons Clause license; see LICENSE.md.").small().weak());
                ui.add_space(8.0);
                close = ui.button("Close").clicked();
            });
        });
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_about = false;
        }
    }

    fn files_tab(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label("Corrupt:");
                let before = self.mode;
                ui.radio_value(&mut self.mode, Mode::Files, "Individual files");
                ui.radio_value(&mut self.mode, Mode::Folder, "A whole folder");
                if self.mode != before && self.mode == Mode::Files {
                    self.scramble = false;
                }
            });
            ui.add_space(4.0);
            egui::Grid::new("io").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                if ui.button("Choose input…").clicked() {
                    self.choose_input();
                }
                let input = match self.mode {
                    Mode::Files => match self.files.as_slice() {
                        [] => String::new(),
                        [one] => one.display().to_string(),
                        [first, rest @ ..] => format!("{} and {} more", first.display(), rest.len()),
                    },
                    Mode::Folder => show_path(&self.folder),
                };
                path_label(ui, &input, if self.mode == Mode::Files { "No files chosen" } else { "No folder chosen" });
                ui.end_row();

                if ui.button("Choose output…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().set_title("Where to write the corrupted output").pick_folder() {
                        self.out_dir = Some(d);
                    }
                }
                path_label(ui, &show_path(&self.out_dir), "No output folder chosen");
                ui.end_row();

                if self.mode == Mode::Folder {
                    ui.label("Output name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.custom_name)
                            .hint_text("Blank = same name as the input folder")
                            .desired_width(f32::INFINITY),
                    );
                    ui.end_row();
                }
            });
            if self.mode == Mode::Files {
                ui.checkbox(&mut self.add_suffix, "Add \"-corrupted\" to file names")
                    .on_hover_text("test.png becomes test-corrupted.png");
            }
        });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("General").strong());
            egui::Grid::new("general").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Corrupt every");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.every).range(1..=u64::MAX));
                    ui.label("th byte");
                });
                ui.end_row();

                ui.label("Start byte");
                ui.add(egui::DragValue::new(&mut self.start));
                ui.end_row();

                ui.label("End byte");
                ui.horizontal(|ui| {
                    ui.add_enabled(!self.auto_end, egui::DragValue::new(&mut self.end));
                    ui.checkbox(&mut self.auto_end, "End of file");
                });
                ui.end_row();

                ui.label("Operation");
                egui::ComboBox::from_id_salt("op").selected_text(self.op.label()).show_ui(ui, |ui| {
                    for op in Operation::ALL {
                        ui.selectable_value(&mut self.op, op, op.label());
                    }
                });
                ui.end_row();

                ui.label("Old byte");
                byte_edit(ui, &mut self.old);
                ui.end_row();

                ui.label("New byte");
                ui.add_enabled_ui(self.op != Operation::Delete, |ui| byte_edit(ui, &mut self.new));
                ui.end_row();
            });
            ui.label(
                RichText::new("Bytes equal to the old byte, at every Nth position from the start byte, get replaced, \
                               have the new byte inserted after them, or get deleted.")
                    .small()
                    .weak(),
            );
        });

        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Auto change before each run").strong());
            egui::Grid::new("auto").num_columns(5).spacing([8.0, 6.0]).show(ui, |ui| {
                for (label, a) in [
                    ("Corrupt every", &mut self.auto_every),
                    ("Start byte", &mut self.auto_start),
                    ("Old byte", &mut self.auto_old),
                    ("New byte", &mut self.auto_new),
                ] {
                    ui.checkbox(&mut a.enabled, label);
                    ui.add_enabled_ui(a.enabled, |ui| {
                        ui.label("by");
                    });
                    ui.add_enabled(a.enabled, egui::DragValue::new(&mut a.min));
                    ui.add_enabled_ui(a.enabled, |ui| {
                        ui.label("to");
                    });
                    ui.add_enabled(a.enabled, egui::DragValue::new(&mut a.max));
                    ui.end_row();
                }
            });
        });

        ui.add_enabled_ui(self.mode == Mode::Folder, |ui| {
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Folder corruption").strong());
                ui.horizontal(|ui| {
                    ui.label("File types:");
                    ui.add(egui::TextEdit::singleline(&mut self.folder_types).desired_width(f32::INFINITY));
                });
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.folder_except, false, "Corrupt only these types");
                    ui.radio_value(&mut self.folder_except, true, "Corrupt all except these types");
                });
                ui.label(
                    RichText::new("Leave blank to corrupt everything. Other files are copied unchanged.").small().weak(),
                );
            });
        });
        if self.mode == Mode::Files {
            ui.label(RichText::new("Folder settings apply when corrupting a whole folder.").weak());
        }
    }

    fn scramble_tab(&mut self, ui: &mut egui::Ui) {
        if self.mode != Mode::Folder {
            ui.label(RichText::new("Folder scramble works when corrupting a whole folder (see Files and Folders).").weak());
        }
        ui.add_enabled_ui(self.mode == Mode::Folder, |ui| {
            ui.checkbox(&mut self.scramble, "Scramble file names after corrupting")
                .on_hover_text("Shuffles the names of files with the same extension in the output folder.");
            ui.add_enabled_ui(self.scramble, |ui| {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.button("Choose folder…").clicked() {
                            let mut dlg = rfd::FileDialog::new().set_title("Folder to scramble (inside the input folder)");
                            if let Some(f) = &self.folder {
                                dlg = dlg.set_directory(f);
                            }
                            if let Some(d) = dlg.pick_folder() {
                                self.scramble_root = Some(d);
                            }
                        }
                        path_label(ui, &show_path(&self.scramble_root), "Whole input folder");
                        if self.scramble_root.is_some() && ui.small_button("Reset").clicked() {
                            self.scramble_root = None;
                        }
                    });
                    ui.label("File types to scramble:");
                    ui.add(egui::TextEdit::multiline(&mut self.scramble_types).desired_rows(2).desired_width(f32::INFINITY));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.scramble_except, false, "Only these types");
                        ui.radio_value(&mut self.scramble_except, true, "All except these types");
                    });
                    ui.checkbox(&mut self.scramble_subfolders, "Also scramble inside subfolders");
                });
            });
        });
    }

    fn log_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Log").strong());
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(self.log.clone());
            }
            if ui.small_button("Clear").clicked() {
                self.log.clear();
            }
        });
        egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.log.as_str())
                        .font(egui::TextStyle::Monospace)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
            });
        });
    }

    fn choose_input(&mut self) {
        match self.mode {
            Mode::Files => {
                if let Some(f) = rfd::FileDialog::new().set_title("Files to corrupt").pick_files() {
                    self.files = f;
                }
            }
            Mode::Folder => {
                if let Some(d) = rfd::FileDialog::new().set_title("Folder to corrupt").pick_folder() {
                    self.folder = Some(d);
                }
            }
        }
    }

    fn log(&mut self, level: Level, text: &str) {
        let tag = match level {
            Level::Info => "Info",
            Level::Warning => "Warning",
            Level::Error => "ERROR",
        };
        self.log += &format!("[{tag}] {text}\n");
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(out_dir) = self.out_dir.clone() else {
            self.notice = Some("Choose an output folder first.".into());
            return;
        };
        let input = match self.mode {
            Mode::Files if !self.files.is_empty() => Input::Files(self.files.clone()),
            Mode::Folder if self.folder.is_some() => Input::Folder(self.folder.clone().unwrap()),
            _ => {
                self.notice = Some("Choose what to corrupt first.".into());
                return;
            }
        };

        // Apply "auto change" offsets; the new values stay in the form, like the original app.
        self.every = self.auto_every.apply(self.every as i64, 1, i64::MAX) as u64;
        self.start = self.auto_start.apply(self.start as i64, 0, i64::MAX) as u64;
        self.old = self.auto_old.apply(self.old as i64, 0, 255) as u8;
        self.new = self.auto_new.apply(self.new as i64, 0, 255) as u8;

        let settings = CorruptSettings {
            every: self.every,
            start: self.start,
            end: (!self.auto_end).then_some(self.end),
            op: self.op,
            old: self.old,
            new: self.new,
        };
        let filter = TypeFilter::parse(&self.folder_types, self.folder_except);
        self.log(
            Level::Info,
            &format!(
                "Starting: {} every {}th byte from {} to {}, old {} → new {}{}",
                self.op.label(),
                settings.every,
                settings.start,
                settings.end.map_or("end".into(), |e| e.to_string()),
                settings.old,
                settings.new,
                if self.mode == Mode::Folder { format!(", corrupting {}", filter.describe()) } else { String::new() },
            ),
        );

        let job = Job {
            input,
            out_dir,
            add_suffix: self.add_suffix,
            custom_name: self.custom_name.clone(),
            filter,
            settings,
            scramble: (self.mode == Mode::Folder && self.scramble).then(|| ScrambleJob {
                root: self.scramble_root.clone(),
                filter: TypeFilter::parse(&self.scramble_types, self.scramble_except),
                subfolders: self.scramble_subfolders,
            }),
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (ctx, cancel2) = (ctx.clone(), cancel.clone());
        std::thread::spawn(move || {
            let mut emit = |e| {
                let _ = tx.send(e);
                ctx.request_repaint();
            };
            let result = core::run(&job, &cancel2, &mut emit);
            emit(Event::Finished(result));
        });
        self.progress = 0.0;
        self.running = Some(Running { cancel, rx });
    }

    fn stop(&mut self) {
        if let Some(r) = &self.running {
            r.cancel.store(true, Ordering::Relaxed);
            self.log(Level::Warning, "Stopping…");
        }
    }

    fn poll_worker(&mut self) {
        let Some(r) = &self.running else { return };
        let events: Vec<Event> = r.rx.try_iter().collect();
        for e in events {
            match e {
                Event::Log(level, text) => self.log(level, &text),
                Event::Progress(p) => self.progress = p,
                Event::Finished(result) => {
                    self.running = None;
                    match result {
                        Ok(summary) => {
                            self.progress = 1.0;
                            self.log(Level::Info, &summary);
                            self.notice = Some(format!("Done! {summary}"));
                        }
                        Err(err) => {
                            self.log(Level::Error, &err);
                            self.notice = Some(err);
                        }
                    }
                }
            }
        }
    }
}

fn show_path(p: &Option<PathBuf>) -> String {
    p.as_deref().map(Path::display).map(|d| d.to_string()).unwrap_or_default()
}

fn path_label(ui: &mut egui::Ui, text: &str, placeholder: &str) {
    if text.is_empty() {
        ui.label(RichText::new(placeholder).color(Color32::GRAY).italics());
    } else {
        ui.add(egui::Label::new(text).truncate()).on_hover_text(text);
    }
}

/// Byte value editor showing both decimal and hex.
fn byte_edit(ui: &mut egui::Ui, value: &mut u8) {
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(value).range(0..=255));
        ui.label(RichText::new(format!("0x{value:02X}")).weak().monospace());
    });
}
