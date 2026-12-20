//! Layar pembuatan brankas dan layar kunci (masukkan password).

use eframe::egui::{self, Align2, Color32, FontId, Frame, Key, Margin, RichText, Sense, Stroke, UiBuilder, vec2};
use egui_phosphor::regular as ph;

use crate::app::{App, Screen};
use crate::theme;
use crate::util;
use crate::vault::MIN_PASSWORD_LEN;

pub fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().rect_filled(rect, theme::rounding((size * 0.28) as u8), theme::ACCENT);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        ph::SHIELD_CHECK,
        FontId::proportional(size * 0.6),
        Color32::from_rgb(0x04, 0x20, 0x16),
    );
}

impl App {
    pub fn ui_lock(&mut self, ui: &mut egui::Ui) {
        if self.screen == Screen::Choose {
            self.ui_choose(ui);
            return;
        }
        let setup = self.screen == Screen::Setup;
        let busy = self.auth_rx.is_some();
        let cooldown = self.locked_until.is_some_and(|t| std::time::Instant::now() < t);

        egui::CentralPanel::default().frame(Frame::new().fill(theme::BG)).show(ui, |ui| {
            let avail = ui.available_rect_before_wrap();
            let card_w = 430.0_f32.min(avail.width() - 32.0);
            let top = (avail.top() + (avail.height() - 560.0) / 2.0).max(avail.top() + 16.0);
            let rect = egui::Rect::from_min_size(
                egui::pos2(avail.center().x - card_w / 2.0, top),
                vec2(card_w, avail.bottom() - top),
            );
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
              // Bisa digulir: layar pendek / keyboard layar tidak boleh memotong form.
              egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    logo(ui, 44.0);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(RichText::new("NEUN").size(22.0).strong());
                        ui.label(RichText::new("V A U L T").size(11.0).color(theme::ACCENT));
                    });
                });
                ui.add_space(18.0);

                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::rounding(14))
                    .inner_margin(Margin::same(24))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(if setup { "Buat brankas baru" } else { "Buka brankas" })
                                .size(21.0)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(if setup {
                                "Pilih password utama. Password ini mengunci semua file di brankas."
                            } else {
                                "Masukkan password untuk mendekripsi file Anda."
                            })
                            .color(theme::TEXT_DIM)
                            .size(13.0),
                        );
                        ui.add_space(14.0);

                        let mut submit = false;
                        ui.label(RichText::new("Password").size(12.0).color(theme::TEXT_DIM));
                        let r1 = ui.add_enabled(
                            !busy,
                            egui::TextEdit::singleline(&mut self.pw)
                                .password(!self.show_pw)
                                .hint_text("Password utama")
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8)),
                        );
                        if r1.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            submit = true;
                        } else if !busy && ui.memory(|m| m.focused().is_none()) {
                            r1.request_focus();
                        }

                        if setup {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Ulangi password").size(12.0).color(theme::TEXT_DIM));
                            let r2 = ui.add_enabled(
                                !busy,
                                egui::TextEdit::singleline(&mut self.pw2)
                                    .password(!self.show_pw)
                                    .hint_text("Ketik ulang password")
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(10, 8)),
                            );
                            if r2.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                submit = true;
                            }

                            // Indikator kekuatan password
                            let (score, label) = util::password_strength(&self.pw);
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let colors = [theme::DANGER, theme::DANGER, theme::WARN, theme::ACCENT, theme::ACCENT_HOVER];
                                for i in 0..4u8 {
                                    let (r, _) = ui.allocate_exact_size(vec2(44.0, 5.0), Sense::hover());
                                    let filled = if self.pw.is_empty() { 0 } else { score.max(1) };
                                    let col = if i < filled { colors[score as usize] } else { theme::BORDER };
                                    ui.painter().rect_filled(r, theme::rounding(3), col);
                                }
                                if !self.pw.is_empty() {
                                    ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
                                } else {
                                    ui.label(
                                        RichText::new(format!("Minimal {MIN_PASSWORD_LEN} karakter"))
                                            .size(12.0)
                                            .color(theme::TEXT_MUTE),
                                    );
                                }
                            });
                        }

                        ui.add_space(2.0);
                        ui.checkbox(&mut self.show_pw, "Tampilkan password");
                        ui.add_space(6.0);

                        if let Some(err) = &self.auth_err {
                            ui.label(RichText::new(format!("{}  {err}", ph::WARNING)).color(theme::DANGER).size(13.0));
                            ui.add_space(2.0);
                        }

                        let label = if busy {
                            "Memproses kunci…".to_string()
                        } else if setup {
                            format!("{}  Buat Brankas", ph::LOCK_KEY)
                        } else {
                            format!("{}  Buka Brankas", ph::LOCK_KEY_OPEN)
                        };
                        let btn = egui::Button::new(RichText::new(label).strong().color(Color32::from_rgb(0x04, 0x20, 0x16)))
                            .fill(theme::ACCENT)
                            .min_size(vec2(ui.available_width(), 38.0));
                        if ui.add_enabled(!busy && !cooldown, btn).clicked() {
                            submit = true;
                        }
                        if busy {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Menurunkan kunci enkripsi (Argon2id)…").color(theme::TEXT_DIM).size(12.0));
                            });
                        }
                        if submit && !cooldown {
                            self.submit_auth();
                        }

                        if setup {
                            ui.add_space(10.0);
                            Frame::new()
                                .fill(Color32::from_rgb(0x2a, 0x20, 0x0a))
                                .stroke(Stroke::new(1.0, Color32::from_rgb(0x5c, 0x45, 0x10)))
                                .corner_radius(theme::rounding(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}  Tidak ada fitur \"lupa password\". Jika password hilang, file di brankas tidak dapat dipulihkan oleh siapa pun.",
                                            ph::WARNING
                                        ))
                                        .size(12.5)
                                        .color(theme::WARN),
                                    );
                                });
                        }
                    });

                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}  Folder brankas: {}", ph::HARD_DRIVES, self.location_label()))
                            .size(11.5)
                            .color(theme::TEXT_MUTE),
                    );
                    if !busy && ui.small_button("Ganti folder…").clicked() {
                        self.choose_folder();
                    }
                });
                ui.label(
                    RichText::new(format!("{}  Argon2id  ·  XChaCha20-Poly1305  ·  tanpa koneksi internet", ph::SHIELD_CHECK))
                        .size(11.5)
                        .color(theme::TEXT_MUTE),
                );
              });
            });
        });
    }
}

impl App {
    /// Layar pertama: pilih folder brankas (biasanya di dalam folder yang disinkronkan).
    fn ui_choose(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().frame(Frame::new().fill(theme::BG)).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let avail = ui.available_width();
                let card_w = 460.0_f32.min(avail - 32.0).max(240.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    logo(ui, 52.0);
                    ui.add_space(8.0);
                    ui.label(RichText::new("NEUN Vault").size(22.0).strong());
                    ui.add_space(14.0);
                    ui.allocate_ui(vec2(card_w, 0.0), |ui| {
                        Frame::new()
                            .fill(theme::SURFACE)
                            .stroke(Stroke::new(1.0, theme::BORDER))
                            .corner_radius(theme::rounding(14))
                            .inner_margin(Margin::same(20))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new("Pilih folder brankas").size(19.0).strong());
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Untuk membuat brankas baru, pilih folder kosong. Untuk memakai brankas yang sudah ada \
                                         (mis. dari perangkat lain), pilih folder yang sama yang disinkronkan Syncthing, \
                                         Google Drive, OneDrive, atau Dropbox, lalu masukkan password yang sama.",
                                    )
                                    .color(theme::TEXT_DIM)
                                    .size(13.0),
                                );
                                ui.add_space(12.0);
                                let btn = egui::Button::new(
                                    RichText::new(format!("{}  Pilih folder…", ph::FOLDER_OPEN)).strong().color(Color32::from_rgb(0x04, 0x20, 0x16)),
                                )
                                .fill(theme::ACCENT)
                                .min_size(vec2(ui.available_width(), 44.0));
                                if ui.add(btn).clicked() {
                                    self.choose_folder();
                                }
                                if let Some(err) = &self.auth_err {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(format!("{}  {err}", ph::WARNING)).color(theme::DANGER).size(13.0));
                                }
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(format!("{}  Folder sementara (hasil dekripsi) dan setelan disimpan terpisah di perangkat ini, tidak ikut tersinkron.", ph::SHIELD_CHECK))
                                        .size(11.5)
                                        .color(theme::TEXT_MUTE),
                                );
                            });
                    });
                });
            });
        });
    }
}
