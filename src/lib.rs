//! NEUN Vault: brankas file terenkripsi, offline-first, sinkron lewat folder sinkron eksternal.
//! TIDAK ada kode jaringan di crate ini (tanpa HTTP client, tanpa telemetri).

pub mod app;
pub mod crypto;
pub mod jobs;
pub mod local;
pub mod model;
pub mod network;
pub mod platform;
pub mod storage;
pub mod sync;
pub mod theme;
pub mod ui_dialogs;
pub mod ui_explorer;
pub mod ui_lock;
pub mod ui_mobile;
pub mod util;
pub mod vault;
pub mod watch;

#[cfg(target_os = "android")]
pub mod android;

use app::{App, Screen};
use eframe::egui;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.tick();
        let ctx = ui.ctx().clone();
        match self.screen {
            Screen::Unlocked => {
                if self.compact {
                    self.ui_mobile(ui);
                } else {
                    self.ui_main(ui);
                }
                self.ui_dialogs(&ctx);
            }
            Screen::Choose | Screen::Setup | Screen::Locked => {
                self.ui_lock(ui);
                self.draw_toasts(&ctx);
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        App::on_exit(self);
    }
}

#[cfg(not(target_os = "android"))]
fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png")).ok()?.to_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(app::APP_NAME)
        .with_inner_size([1180.0, 740.0])
        .with_min_inner_size([360.0, 480.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(app::APP_NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: android_activity::AndroidApp) {
    android::init(&app);
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let _ = eframe::run_native(app::APP_NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))));
}
