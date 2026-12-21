//! Dialog modal: folder baru, ganti nama, hapus, ganti password, pengaturan, tentang, dll.

use eframe::egui::{self, Color32, Frame, Key, Margin, RichText, Stroke, Ui, vec2};
use egui_phosphor::regular as ph;

use crate::app::{AfterLock, App, Dialog, ToastKind, APP_NAME};
use crate::theme;
use crate::util;
use crate::vault::{VaultError, MIN_PASSWORD_LEN};

fn title(ui: &mut Ui, icon: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(20.0).color(theme::ACCENT));
        ui.label(RichText::new(text).size(18.0).strong());
    });
    ui.add_space(6.0);
}

fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::from_rgb(0x04, 0x20, 0x16)))
        .fill(theme::ACCENT)
        .min_size(vec2(100.0, 32.0))
}

fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE))
        .fill(Color32::from_rgb(0xb9, 0x1c, 0x1c))
        .min_size(vec2(100.0, 32.0))
}

fn err_label(ui: &mut Ui, err: &Option<String>) {
    if let Some(e) = err {
        ui.label(RichText::new(format!("{}  {e}", ph::WARNING)).color(theme::DANGER).size(12.5));
    }
}

fn pw_field(ui: &mut Ui, value: &mut String, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .password(true)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 7)),
    )
}

impl App {
    pub fn ui_dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.dialog.take() else { return };
        let mut close = false;

        let modal = egui::Modal::new(egui::Id::unique("app-dialog"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(
                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::rounding(14))
                    .inner_margin(Margin::same(20)),
            );
        let resp = modal.show(ctx, |ui| {
            ui.set_width(400.0);
            match &mut dlg {
                Dialog::NewFolder { name, err } => {
                    title(ui, ph::FOLDER_SIMPLE_PLUS, "Folder baru");
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 7)));
                    r.request_focus();
                    err_label(ui, err);
                    ui.add_space(8.0);
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.add(primary("Buat")).clicked() || enter {
                            let n = name.clone();
                            let cwd = self.cwd.clone();
                            if let Some(v) = self.vault.as_mut() {
                                match v.create_folder(cwd.as_deref(), &n) {
                                    Ok(id) => {
                                        let _ = v.save();
                                        self.selected = vec![id];
                                        close = true;
                                    }
                                    Err(e) => *err = Some(e.to_string()),
                                }
                            }
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Rename { id, name, err } => {
                    title(ui, ph::PENCIL_SIMPLE, "Ganti nama");
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 7)));
                    r.request_focus();
                    err_label(ui, err);
                    ui.add_space(8.0);
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.add(primary("Simpan")).clicked() || enter {
                            if let Some(v) = self.vault.as_mut() {
                                match v.rename(id, name) {
                                    Ok(()) => {
                                        let _ = v.save();
                                        close = true;
                                    }
                                    Err(e) => *err = Some(e.to_string()),
                                }
                            }
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Delete { ids } => {
                    title(ui, ph::TRASH, "Hapus permanen?");
                    let names: Vec<String> = ids
                        .iter()
                        .filter_map(|i| self.vault.as_ref().and_then(|v| v.get(i)).map(|e| e.name.clone()))
                        .collect();
                    ui.label(RichText::new(format!("{} item akan dihapus dari brankas dan tidak bisa dikembalikan.", ids.len())).color(theme::TEXT_DIM));
                    ui.add_space(6.0);
                    for n in names.iter().take(5) {
                        ui.label(RichText::new(format!("•  {n}")).size(13.0));
                    }
                    if names.len() > 5 {
                        ui.label(RichText::new(format!("…dan {} lainnya", names.len() - 5)).size(12.5).color(theme::TEXT_MUTE));
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(danger("Hapus")).clicked() {
                            let ids = ids.clone();
                            self.confirm_delete(ids);
                            close = true;
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::ChangePassword { old, new, confirm, err } => {
                    title(ui, ph::KEY, "Ganti password utama");
                    ui.label(RichText::new("File tidak perlu dienkripsi ulang; hanya kunci utama yang dibungkus ulang.").size(12.5).color(theme::TEXT_DIM));
                    ui.add_space(6.0);
                    pw_field(ui, old, "Password saat ini");
                    pw_field(ui, new, "Password baru");
                    let (score, label) = util::password_strength(new);
                    if !new.is_empty() {
                        ui.label(RichText::new(format!("Kekuatan: {label} ({score}/4)")).size(12.0).color(theme::TEXT_DIM));
                    }
                    pw_field(ui, confirm, "Ulangi password baru");
                    err_label(ui, err);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary("Ubah")).clicked() {
                            if new != confirm {
                                *err = Some("Konfirmasi password tidak sama.".into());
                            } else if new.chars().count() < MIN_PASSWORD_LEN {
                                *err = Some(VaultError::WeakPassword.to_string());
                            } else if let Some(v) = self.vault.as_mut() {
                                match v.change_password(old, new) {
                                    Ok(()) => {
                                        close = true;
                                        self.toasts.push(crate::app::Toast {
                                            text: "Password berhasil diganti.".into(),
                                            kind: ToastKind::Ok,
                                            born: std::time::Instant::now(),
                                        });
                                    }
                                    Err(e) => *err = Some(e.to_string()),
                                }
                            }
                            if close {
                                zeroize::Zeroize::zeroize(old);
                                zeroize::Zeroize::zeroize(new);
                                zeroize::Zeroize::zeroize(confirm);
                            }
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                            zeroize::Zeroize::zeroize(old);
                            zeroize::Zeroize::zeroize(new);
                            zeroize::Zeroize::zeroize(confirm);
                        }
                    });
                }
                Dialog::Settings { minutes } => {
                    title(ui, ph::GEAR, "Pengaturan");
                    ui.label(RichText::new("Kunci otomatis saat tidak aktif").size(12.5).color(theme::TEXT_DIM));
                    egui::ComboBox::from_id_salt("autolock")
                        .selected_text(if *minutes == 0 { "Nonaktif".to_string() } else { format!("{minutes} menit") })
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for m in [0u32, 1, 2, 5, 10, 15, 30, 60] {
                                let l = if m == 0 { "Nonaktif".to_string() } else { format!("{m} menit") };
                                ui.selectable_value(minutes, m, l);
                            }
                        });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Folder brankas (disinkronkan layanan Anda)").size(12.5).color(theme::TEXT_DIM));
                    ui.label(RichText::new(self.location_label()).size(12.5));
                    ui.label(
                        RichText::new("Isi folder ini sudah terenkripsi. Cadangkan seluruh folder untuk membackup brankas.")
                            .size(11.5)
                            .color(theme::TEXT_MUTE),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new("Data lokal perangkat (tidak ikut tersinkron)").size(12.5).color(theme::TEXT_DIM));
                    ui.label(RichText::new(self.local.root.display().to_string()).size(12.5));
                    if !crate::platform::IS_ANDROID
                        && ui.add(egui::Button::new(format!("{}  Buka folder", ph::FOLDER_OPEN))).clicked()
                    {
                        crate::platform::reveal_dir(&self.local.root);
                    }
                    ui.label(
                        RichText::new("Berisi file sementara hasil dekripsi, setelan, dan ID perangkat ini.")
                            .size(11.5)
                            .color(theme::TEXT_MUTE),
                    );
                    ui.add_space(10.0);
                    ui.label(RichText::new("Sinkronisasi jaringan (lintas jaringan)").size(12.5).color(theme::TEXT_DIM));
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.settings.network_enabled, "Aktifkan sinkronisasi jaringan");
                        ui.label(RichText::new("Menggunakan relay terenkripsi (E2E)").size(11.5).color(theme::TEXT_MUTE));
                    });
                    if self.settings.network_enabled {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Alamat relay").size(12.5));
                            egui::TextEdit::singleline(&mut self.settings.network_relay)
                                .hint_text("relay.neun-vault.io:42424")
                                .show(ui);
                        });
                        ui.label(
                            RichText::new("Semua data sudah terenkripsi sebelum dikirim; relay tidak bisa membaca isi.")
                                .size(11.5)
                                .color(theme::TEXT_MUTE),
                        );
                    }
                    ui.add_space(12.0);
                    if ui.add(egui::Button::new(format!("{}  Ganti password utama…", ph::KEY))).clicked() {
                        close = true;
                        self.dialog = Some(Dialog::ChangePassword {
                            old: String::new(),
                            new: String::new(),
                            confirm: String::new(),
                            err: None,
                        });
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary("Simpan")).clicked() {
                            self.settings.auto_lock_minutes = *minutes;
                            self.settings.save(&self.local.settings_path());
                            close = true;
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::About => {
                    ui.horizontal(|ui| {
                        crate::ui_lock::logo(ui, 46.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(APP_NAME).size(20.0).strong());
                            ui.label(RichText::new(format!("Versi {}", env!("CARGO_PKG_VERSION"))).color(theme::TEXT_DIM));
                        });
                    });
                    ui.add_space(10.0);
                    ui.label("Brankas file terenkripsi, 100% lokal. Ditulis dengan Rust dan antarmuka native (tanpa browser).");
                    ui.add_space(8.0);
                    for l in [
                        "Kunci: Argon2id (64 MiB, 3 iterasi) dari password Anda",
                        "File: XChaCha20-Poly1305, per-chunk 64 KiB, terautentikasi",
                        "Nama file & struktur folder juga terenkripsi",
                        "Tidak ada koneksi internet, telemetri, atau cloud",
                    ] {
                        ui.label(RichText::new(format!("{}  {l}", ph::CHECK)).size(12.5).color(theme::TEXT_DIM));
                    }
                    ui.add_space(12.0);
                    if ui.add(primary("Tutup")).clicked() {
                        close = true;
                    }
                }
                Dialog::Unsaved { then } => {
                    title(ui, ph::WARNING_CIRCLE, "Ada perubahan belum disimpan");
                    ui.label(RichText::new("File berikut diubah di luar brankas:").color(theme::TEXT_DIM));
                    ui.add_space(4.0);
                    for i in self.changed_open_files() {
                        ui.label(format!("•  {}", self.open_files[i].name));
                    }
                    ui.add_space(8.0);
                    let then = *then;
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary("Simpan ke brankas")).clicked() {
                            self.save_open_changes();
                            if !matches!(self.dialog, Some(Dialog::Report { .. })) {
                                self.finish_lock(then);
                            }
                            close = true;
                        }
                        if ui.add(danger("Buang perubahan")).clicked() {
                            self.finish_lock(then);
                            close = true;
                        }
                        if ui.add(egui::Button::new("Batal").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::SyncInfo => {
                    title(ui, ph::ARROWS_CLOCKWISE, "Status sinkronisasi");
                    let (dev, conflicts) = self
                        .vault
                        .as_ref()
                        .map(|v| (v.device_name().to_string(), v.conflict_count()))
                        .unwrap_or_default();
                    ui.label(RichText::new(format!("Perangkat ini: {dev}")).size(12.5).color(theme::TEXT_DIM));
                    ui.label(RichText::new(format!("Folder: {}", self.location_label())).size(12.5).color(theme::TEXT_DIM));
                    ui.add_space(6.0);
                    let warns = self.warnings();
                    if warns.is_empty() {
                        ui.label(format!("{}  Tidak ada masalah sinkronisasi.", ph::CHECK));
                    }
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        for w in warns.iter() {
                            ui.label(RichText::new(format!("•  {w}")).size(12.5).color(theme::WARN));
                            ui.add_space(2.0);
                        }
                    });
                    if conflicts > 0 {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "{conflicts} salinan konflik: dua perangkat mengubah isi file yang sama. Kedua versi disimpan; hapus salah satu setelah dibandingkan."
                            ))
                            .size(12.5),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary("Segarkan")).clicked() {
                            self.refresh_vault(true);
                        }
                        if ui.add(egui::Button::new("Tutup").min_size(vec2(80.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Report { title: t, lines } => {
                    title(ui, ph::WARNING_CIRCLE, t);
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for l in lines.iter() {
                            ui.label(RichText::new(format!("•  {l}")).size(12.5));
                        }
                    });
                    ui.add_space(10.0);
                    if ui.add(primary("OK")).clicked() {
                        close = true;
                    }
                }
            }
        });

        let esc_closes = !matches!(dlg, Dialog::Unsaved { .. });
        if resp.should_close() && esc_closes {
            close = true;
        }
        // Jangan menimpa dialog baru yang dibuka dari dalam dialog ini.
        if !close && self.dialog.is_none() {
            self.dialog = Some(dlg);
        }
        let _ = AfterLock::Lock;
    }
}
