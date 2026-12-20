//! Tata letak satu kolom untuk layar sempit (ponsel): daftar file besar ramah sentuhan,
//! breadcrumb, bilah bawah, tekan-lama untuk memilih banyak, dan tombol kembali Android.
//! Layar lebar tetap memakai tata letak tiga panel di `ui_explorer.rs`.

use eframe::egui::{self, vec2, Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, RichText, Sense, Stroke, Ui};
use egui_phosphor::regular as ph;

use crate::app::{Action, App, Dialog};
use crate::theme;
use crate::util;

const ROW_H: f32 = 64.0;
const BTN: f32 = 44.0;

fn big_btn(ui: &mut Ui, icon: &str, tip: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(icon).size(22.0)).min_size(vec2(BTN, BTN)).frame(false)).on_hover_text(tip)
}

impl App {
    pub fn ui_mobile(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut actions: Vec<Action> = Vec::new();

        // Tombol kembali Android (dipetakan winit ke BrowserBack) / Escape.
        if self.dialog.is_none() && ctx.input(|i| i.key_pressed(Key::BrowserBack) || i.key_pressed(Key::Escape)) {
            if self.select_mode {
                self.select_mode = false;
                self.selected.clear();
            } else if self.show_search {
                self.show_search = false;
                self.search.clear();
            } else if self.cwd.is_some() {
                actions.push(Action::Up);
            }
        }
        if self.select_mode && self.selected.is_empty() {
            self.select_mode = false;
        }

        egui::Panel::top("m_top")
            .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(6, 4)))
            .show_separator_line(true)
            .show(ui, |ui| self.m_topbar(ui, &mut actions));

        egui::Panel::bottom("m_bottom")
            .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(10, 6)))
            .show_separator_line(true)
            .show(ui, |ui| self.m_bottombar(ui, &mut actions));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG).inner_margin(Margin::symmetric(0, 0)))
            .show(ui, |ui| self.m_list(ui, &mut actions));

        self.draw_toasts(&ctx);
        for a in actions {
            self.apply(a);
        }
    }

    fn m_topbar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if self.select_mode {
                if big_btn(ui, ph::X, "Batal pilih").clicked() {
                    self.select_mode = false;
                    self.selected.clear();
                }
                ui.label(RichText::new(format!("{} dipilih", self.selected.len())).size(18.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if big_btn(ui, ph::TRASH, "Hapus").clicked() {
                        actions.push(Action::Delete(self.selected.clone()));
                    }
                    if self.selected.len() == 1 && big_btn(ui, ph::PENCIL_SIMPLE, "Ganti nama").clicked() {
                        actions.push(Action::Rename(self.selected[0].clone()));
                    }
                    if big_btn(ui, ph::EXPORT, "Ekspor").clicked() {
                        actions.push(Action::Export(self.selected.clone()));
                    }
                    if big_btn(ui, ph::CHECKS, "Pilih semua").clicked() {
                        actions.push(Action::SelectAll);
                    }
                });
                return;
            }
            if self.cwd.is_some() {
                if big_btn(ui, ph::ARROW_LEFT, "Naik satu level").clicked() {
                    actions.push(Action::Up);
                }
            } else {
                ui.add_space(8.0);
                crate::ui_lock::logo(ui, 26.0);
                ui.add_space(4.0);
            }
            let title = match &self.cwd {
                Some(id) => self.vault.as_ref().and_then(|v| v.get(id)).map(|e| e.name.clone()).unwrap_or_default(),
                None => "Brankas".to_string(),
            };
            ui.label(RichText::new(title).size(19.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(RichText::new(ph::DOTS_THREE_VERTICAL).size(22.0), |ui| {
                    ui.set_min_width(210.0);
                    if ui.button(format!("{}  Status sinkronisasi", ph::ARROWS_CLOCKWISE)).clicked() {
                        self.dialog = Some(Dialog::SyncInfo);
                        ui.close();
                    }
                    if ui.button(format!("{}  Pengaturan", ph::GEAR)).clicked() {
                        self.dialog = Some(Dialog::Settings { minutes: self.settings.auto_lock_minutes });
                        ui.close();
                    }
                    if ui.button(format!("{}  Tentang", ph::INFO)).clicked() {
                        self.dialog = Some(Dialog::About);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(format!("{}  Kunci brankas", ph::LOCK)).clicked() {
                        actions.push(Action::Lock);
                        ui.close();
                    }
                });
                if big_btn(ui, ph::ARROWS_CLOCKWISE, "Segarkan").clicked() {
                    actions.push(Action::Refresh);
                }
                if big_btn(ui, ph::MAGNIFYING_GLASS, "Cari").clicked() {
                    self.show_search = !self.show_search;
                    if !self.show_search {
                        self.search.clear();
                    }
                }
            });
        });
        if self.show_search {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Cari di seluruh brankas…")
                    .desired_width(f32::INFINITY)
                    .font(FontId::proportional(17.0))
                    .margin(Margin::symmetric(10, 8)),
            );
        }
        // Breadcrumb yang bisa digeser mendatar.
        if self.search.trim().is_empty() && self.cwd.is_some() {
            let crumbs: Vec<(Option<String>, String)> = self
                .vault
                .as_ref()
                .map(|v| v.breadcrumb(self.cwd.as_deref()).iter().map(|e| (Some(e.id.clone()), e.name.clone())).collect())
                .unwrap_or_default();
            egui::ScrollArea::horizontal().id_salt("m_crumbs").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new("Brankas").frame(false).min_size(vec2(0.0, 34.0))).clicked() {
                        actions.push(Action::Navigate(None));
                    }
                    for (id, name) in crumbs {
                        ui.label(RichText::new("›").color(theme::TEXT_MUTE));
                        if ui.add(egui::Button::new(name).frame(false).min_size(vec2(0.0, 34.0))).clicked() {
                            actions.push(Action::Navigate(id));
                        }
                    }
                });
            });
        }
    }

    fn m_bottombar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if !self.jobs.is_empty() {
            for j in self.jobs.iter() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&j.title).size(12.5).color(theme::TEXT_DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(ph::X).clicked() {
                            actions.push(Action::CancelJob(j.id));
                        }
                        ui.add(egui::ProgressBar::new(j.progress.fraction()).fill(theme::ACCENT).desired_width(ui.available_width()));
                    });
                });
            }
        }
        ui.horizontal(|ui| {
            let add = egui::Button::new(RichText::new(format!("{}  Tambah", ph::PLUS)).size(17.0).strong().color(Color32::from_rgb(0x04, 0x20, 0x16)))
                .fill(theme::ACCENT)
                .min_size(vec2(130.0, BTN));
            ui.menu_button_like(add, |ui| {
                ui.set_min_width(200.0);
                if ui.add(egui::Button::new(format!("{}  Tambah file…", ph::FILE_PLUS)).min_size(vec2(200.0, 40.0))).clicked() {
                    actions.push(Action::AddFiles);
                    ui.close();
                }
                if ui.add(egui::Button::new(format!("{}  Folder baru", ph::FOLDER_SIMPLE_PLUS)).min_size(vec2(200.0, 40.0))).clicked() {
                    actions.push(Action::NewFolder);
                    ui.close();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (nw, nc) = (self.warnings().len(), self.vault.as_ref().map(|v| v.conflict_count()).unwrap_or(0));
                if nw + nc > 0 {
                    let t = if nc > 0 { format!("{} {nc}", ph::WARNING) } else { format!("{} {nw}", ph::WARNING) };
                    if ui.add(egui::Button::new(RichText::new(t).color(theme::WARN)).min_size(vec2(BTN, BTN)).frame(false)).clicked() {
                        self.dialog = Some(Dialog::SyncInfo);
                    }
                }
                if !self.open_files.is_empty() {
                    ui.label(RichText::new(format!("{} {}", ph::WARNING_CIRCLE, self.open_files.len())).color(theme::WARN))
                        .on_hover_text("File terbuka (salinan sementara) dihapus saat brankas dikunci.");
                }
            });
        });
    }

    fn m_list(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let entries = self.visible_entries();
        if entries.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(RichText::new(ph::FOLDER_DASHED).size(54.0).color(theme::TEXT_MUTE));
                let t = if self.search.trim().is_empty() { "Folder ini kosong.\nKetuk Tambah untuk mengenkripsi file." } else { "Tidak ada hasil." };
                ui.label(RichText::new(t).color(theme::TEXT_DIM).size(15.0));
            });
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for e in entries.iter() {
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::click());
                let selected = self.selected.contains(&e.id);
                let p = ui.painter();
                if selected {
                    p.rect_filled(rect, 0.0, theme::ACCENT_SEL);
                } else if resp.is_pointer_button_down_on() {
                    p.rect_filled(rect, 0.0, theme::SURFACE_HI);
                }
                let (icon, color) = self.entry_icon(e);
                let x0 = rect.left() + 16.0;
                p.text(egui::pos2(x0 + 14.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(28.0), color);
                let text_x = x0 + 44.0;
                let right_pad = if self.select_mode { 48.0 } else { 14.0 };
                let max_w = rect.right() - text_x - right_pad;
                let name = crate::util::ellipsize_for(ui, &e.name, 16.5, max_w);
                p.text(egui::pos2(text_x, rect.center().y - 11.0), Align2::LEFT_CENTER, name, FontId::proportional(16.5), theme::TEXT);
                let mut sub = if e.is_folder() {
                    let n = self.vault.as_ref().map(|v| v.children(Some(&e.id)).len()).unwrap_or(0);
                    format!("{n} item")
                } else {
                    format!("{}  ·  {}", util::fmt_size(e.size), util::fmt_date(e.modified))
                };
                let mut sub_color = theme::TEXT_MUTE;
                if e.pending {
                    sub = format!("Menunggu sinkronisasi…  ·  {}", util::fmt_size(e.size));
                    sub_color = theme::WARN;
                } else if e.conflict {
                    sub = format!("Salinan konflik  ·  {}", util::fmt_size(e.size));
                    sub_color = theme::WARN;
                }
                p.text(egui::pos2(text_x, rect.center().y + 12.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.5), sub_color);
                if self.select_mode {
                    let c = egui::pos2(rect.right() - 26.0, rect.center().y);
                    if selected {
                        p.circle_filled(c, 11.0, theme::ACCENT);
                        p.text(c, Align2::CENTER_CENTER, ph::CHECK, FontId::proportional(14.0), Color32::BLACK);
                    } else {
                        p.circle_stroke(c, 11.0, Stroke::new(1.5, theme::TEXT_MUTE));
                    }
                }
                p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::BORDER));

                // Tekan-lama (atau klik kanan) = mulai/ubah pilihan majemuk.
                if resp.long_touched() || resp.secondary_clicked() {
                    self.select_mode = true;
                    if !self.selected.contains(&e.id) {
                        self.selected.push(e.id.clone());
                    }
                } else if resp.clicked() {
                    if self.select_mode {
                        if selected {
                            self.selected.retain(|s| s != &e.id);
                        } else {
                            self.selected.push(e.id.clone());
                        }
                    } else if e.is_folder() {
                        self.search.clear();
                        self.show_search = false;
                        actions.push(Action::Navigate(Some(e.id.clone())));
                    } else {
                        self.selected = vec![e.id.clone()];
                        actions.push(Action::OpenEntry(e.id.clone()));
                    }
                }
            }
            ui.add_space(12.0);
        });
    }
}

/// Tombol yang membuka menu kecil saat diketuk (menu_button dengan tombol kustom).
trait MenuButtonLike {
    fn menu_button_like(&mut self, button: egui::Button<'_>, add: impl FnOnce(&mut Ui));
}

impl MenuButtonLike for Ui {
    fn menu_button_like(&mut self, button: egui::Button<'_>, add: impl FnOnce(&mut Ui)) {
        let resp = self.add(button);
        egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(add);
    }
}
