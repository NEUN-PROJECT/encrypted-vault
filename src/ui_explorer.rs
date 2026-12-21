//! Antarmuka utama bergaya File Explorer: toolbar, pohon folder, daftar/grid, panel detail, status bar.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, Modifiers, PointerButton, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui, vec2,
};
use egui_phosphor::regular as ph;

use crate::app::{Action, App, Dialog, Preview, SortKey, ToastKind};
use crate::jobs;
use crate::theme;
use crate::ui_lock::logo;
use crate::util;
use crate::vault::{Entry, Vault};

const ROW_H: f32 = 36.0;
const TILE_W: f32 = 120.0;
const TILE_H: f32 = 116.0;
const PREVIEW_MAX: u64 = 8 * 1024 * 1024;

struct TreeRow {
    id: Option<String>,
    name: String,
    depth: usize,
    has_kids: bool,
    open: bool,
}

fn push_tree(v: &Vault, expanded: &std::collections::HashSet<String>, parent: Option<&str>, depth: usize, out: &mut Vec<TreeRow>) {
    let mut folders: Vec<&Entry> = v.children(parent).into_iter().filter(|e| e.is_folder()).collect();
    folders.sort_by_key(|e| e.name.to_lowercase());
    for f in folders {
        let has_kids = v.children(Some(&f.id)).iter().any(|c| c.is_folder());
        let open = expanded.contains(&f.id);
        out.push(TreeRow { id: Some(f.id.clone()), name: f.name.clone(), depth, has_kids, open });
        if has_kids && open {
            push_tree(v, expanded, Some(&f.id), depth + 1, out);
        }
    }
}

fn fit_text(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat { font_id: font, color, ..Default::default() },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width.max(10.0),
        max_rows: rows,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

fn pointer_in(ui: &Ui, rect: Rect) -> bool {
    ui.ctx().pointer_hover_pos().is_some_and(|p| rect.contains(p))
}

fn icon_btn(ui: &mut Ui, icon: &str, tip: &str, enabled: bool) -> Response {
    ui.add_enabled(enabled, egui::Button::new(RichText::new(icon).size(17.0)).min_size(vec2(34.0, 32.0)))
        .on_hover_text(tip)
}

fn tool_btn(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> Response {
    ui.add_enabled(enabled, egui::Button::new(format!("{icon}  {label}")).min_size(vec2(0.0, 32.0)))
}

impl App {
    // ====================================================== data tampilan
    pub fn visible_entries(&self) -> Vec<Entry> {
        let Some(v) = &self.vault else { return vec![] };
        let q = self.search.trim().to_lowercase();
        let mut list: Vec<Entry> = if q.is_empty() {
            v.children(self.cwd.as_deref()).into_iter().cloned().collect()
        } else {
            v.entries().iter().filter(|e| e.name.to_lowercase().contains(&q)).cloned().collect()
        };
        let asc = self.sort_asc;
        let key = self.sort;
        list.sort_by(|a, b| {
            // Folder selalu di atas.
            b.is_folder().cmp(&a.is_folder()).then_with(|| {
                let o = match key {
                    SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortKey::Modified => a.modified.cmp(&b.modified),
                    SortKey::Size => a.size.cmp(&b.size),
                    SortKey::Kind => a.extension().cmp(&b.extension()),
                }
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                if asc { o } else { o.reverse() }
            })
        });
        list
    }

    fn location_of(&self, e: &Entry) -> String {
        let Some(v) = &self.vault else { return String::new() };
        let mut parts = vec!["Brankas".to_string()];
        parts.extend(v.breadcrumb(e.parent.as_deref()).iter().map(|x| x.name.clone()));
        parts.join(" › ")
    }

    // ============================================================ utama
    pub fn ui_main(&mut self, ui: &mut Ui) {
        let mut actions: Vec<Action> = Vec::new();
        self.drop_target = None;
        let ctx = ui.ctx().clone();

        if self.dialog.is_none() {
            self.handle_shortcuts(&ctx, &mut actions);
        }

        egui::Panel::top("toolbar")
            .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(12, 8)))
            .show_separator_line(true)
            .show(ui, |ui| self.toolbar(ui, &mut actions));

        egui::Panel::bottom("statusbar")
            .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(14, 6)))
            .show_separator_line(true)
            .show(ui, |ui| self.status_bar(ui, &mut actions));

        egui::Panel::left("tree")
            .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::same(10)))
            .default_size(250.0)
            .min_size(190.0)
            .max_size(420.0)
            .resizable(true)
            .show_separator_line(true)
            .show(ui, |ui| self.sidebar(ui, &mut actions));

        if self.settings.show_details {
            egui::Panel::right("details")
                .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::same(14)))
                .default_size(290.0)
                .min_size(230.0)
                .max_size(460.0)
                .resizable(true)
                .show_separator_line(true)
                .show(ui, |ui| self.details_panel(ui, &mut actions));
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG).inner_margin(Margin::symmetric(8, 6)))
            .show(ui, |ui| self.file_area(ui, &mut actions));

        self.drag_ghost(&ctx);
        self.external_drop_overlay(&ctx);
        self.draw_toasts(&ctx);

        // Selesaikan drag & drop internal.
        if self.dragging.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if ctx.input(|i| i.pointer.any_released()) {
                if let (Some(ids), Some(target)) = (self.dragging.take(), self.drop_target.take()) {
                    let ids: Vec<String> = ids.into_iter().filter(|id| Some(id) != target.as_ref()).collect();
                    if !ids.is_empty() {
                        actions.push(Action::MoveTo(ids, target));
                    }
                }
                self.dragging = None;
            } else if !ctx.input(|i| i.pointer.any_down()) {
                self.dragging = None;
            }
        }

        for a in actions {
            self.apply(a);
        }
    }

    // ===================================================== shortcut
    fn handle_shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let typing = ctx.egui_wants_keyboard_input();
        let (ctrl_f, ctrl_l, ctrl_o, ctrl_shift_n, alt_left, alt_right) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::F),
                i.consume_key(Modifiers::COMMAND, Key::L),
                i.consume_key(Modifiers::COMMAND, Key::O),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::N),
                i.consume_key(Modifiers::ALT, Key::ArrowLeft),
                i.consume_key(Modifiers::ALT, Key::ArrowRight),
            )
        });
        if ctrl_f {
            self.focus_search = true;
        }
        if ctrl_l {
            actions.push(Action::Lock);
        }
        if ctrl_o {
            actions.push(Action::AddFiles);
        }
        if ctrl_shift_n {
            actions.push(Action::NewFolder);
        }
        if alt_left {
            actions.push(Action::Back);
        }
        if alt_right {
            actions.push(Action::Forward);
        }
        if typing {
            if ctx.input(|i| i.key_pressed(Key::Escape)) && !self.search.is_empty() {
                self.search.clear();
            }
            return;
        }
        let (del, f2, enter, back, esc, sel_all) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Delete),
                i.consume_key(Modifiers::NONE, Key::F2),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Backspace),
                i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::COMMAND, Key::A),
            )
        });
        if del && !self.selected.is_empty() {
            actions.push(Action::Delete(self.selected.clone()));
        }
        if f2 && self.selected.len() == 1 {
            actions.push(Action::Rename(self.selected[0].clone()));
        }
        if enter && self.selected.len() == 1 {
            actions.push(Action::OpenEntry(self.selected[0].clone()));
        }
        if back {
            actions.push(Action::Up);
        }
        if esc {
            self.selected.clear();
        }
        if sel_all {
            actions.push(Action::SelectAll);
        }
    }

    // ===================================================== toolbar
    fn toolbar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        // Baris 1: navigasi + breadcrumb + pencarian
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_btn(ui, ph::ARROW_LEFT, "Kembali (Alt+←)", !self.back.is_empty()).clicked() {
                actions.push(Action::Back);
            }
            if icon_btn(ui, ph::ARROW_RIGHT, "Maju (Alt+→)", !self.fwd.is_empty()).clicked() {
                actions.push(Action::Forward);
            }
            let up = icon_btn(ui, ph::ARROW_UP, "Naik satu level (Backspace)", self.cwd.is_some());
            if up.clicked() {
                actions.push(Action::Up);
            }
            ui.add_space(6.0);

            let search_w = 260.0;
            let crumb_w = (ui.available_width() - search_w - 14.0).max(160.0);
            self.breadcrumb(ui, crumb_w, actions);
            ui.add_space(6.0);

            Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(theme::rounding(8))
                .inner_margin(Margin::symmetric(10, 0))
                .show(ui, |ui| {
                    ui.set_width(search_w - 22.0);
                    ui.set_height(30.0);
                    ui.horizontal_centered(|ui| {
                        ui.label(RichText::new(ph::MAGNIFYING_GLASS).color(theme::TEXT_MUTE));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Cari di brankas (Ctrl+F)")
                                .frame(Frame::NONE)
                                .desired_width(f32::INFINITY),
                        );
                        if self.focus_search {
                            r.request_focus();
                            self.focus_search = false;
                        }
                        if !self.search.is_empty() && ui.small_button(ph::X).clicked() {
                            self.search.clear();
                        }
                    });
                });
        });

        ui.add_space(2.0);

        // Baris 2: perintah
        let sel_n = self.selected.len();
        let single_file_or_folder = sel_n == 1;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let add = egui::Button::new(
                RichText::new(format!("{}  Tambah File", ph::PLUS)).strong().color(Color32::from_rgb(0x04, 0x20, 0x16)),
            )
            .fill(theme::ACCENT)
            .min_size(vec2(0.0, 32.0));
            if ui.add(add).on_hover_text("Pilih file untuk dienkripsi (Ctrl+O). Bisa juga seret file ke jendela ini.").clicked() {
                actions.push(Action::AddFiles);
            }
            if tool_btn(ui, ph::FOLDER_PLUS, "Impor Folder", true).clicked() {
                actions.push(Action::AddFolder);
            }
            if tool_btn(ui, ph::FOLDER_SIMPLE_PLUS, "Folder Baru", true).on_hover_text("Ctrl+Shift+N").clicked() {
                actions.push(Action::NewFolder);
            }
            ui.separator();
            if tool_btn(ui, ph::ARROW_SQUARE_OUT, "Buka", single_file_or_folder).on_hover_text("Enter").clicked() {
                actions.push(Action::OpenEntry(self.selected[0].clone()));
            }
            if tool_btn(ui, ph::EXPORT, "Ekspor", sel_n > 0).on_hover_text("Dekripsi dan simpan salinan ke folder lain").clicked() {
                actions.push(Action::Export(self.selected.clone()));
            }
            if tool_btn(ui, ph::PENCIL_SIMPLE, "Ganti Nama", single_file_or_folder).on_hover_text("F2").clicked() {
                actions.push(Action::Rename(self.selected[0].clone()));
            }
            let del = egui::Button::new(RichText::new(format!("{}  Hapus", ph::TRASH)).color(if sel_n > 0 { theme::DANGER } else { theme::TEXT_MUTE }))
                .min_size(vec2(0.0, 32.0));
            if ui.add_enabled(sel_n > 0, del).on_hover_text("Delete").clicked() {
                actions.push(Action::Delete(self.selected.clone()));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let lock = egui::Button::new(RichText::new(format!("{}  Kunci", ph::LOCK_KEY)).strong())
                    .min_size(vec2(0.0, 32.0));
                if ui.add(lock).on_hover_text("Kunci brankas (Ctrl+L)").clicked() {
                    actions.push(Action::Lock);
                }
                ui.add_space(4.0);
                let det = if self.settings.show_details { theme::ACCENT } else { theme::TEXT_DIM };
                if ui
                    .add(egui::Button::new(RichText::new(ph::SIDEBAR_SIMPLE).size(17.0).color(det)).min_size(vec2(34.0, 32.0)))
                    .on_hover_text("Tampilkan/sembunyikan panel detail")
                    .clicked()
                {
                    self.settings.show_details = !self.settings.show_details;
                    self.settings.save(&self.local.settings_path());
                }
                let (icon, tip) = if self.settings.grid_view { (ph::LIST, "Tampilan daftar") } else { (ph::SQUARES_FOUR, "Tampilan ikon") };
                if icon_btn(ui, icon, tip, true).clicked() {
                    self.settings.grid_view = !self.settings.grid_view;
                    self.settings.save(&self.local.settings_path());
                }
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(format!(
                        "{} {}",
                        match self.sort {
                            SortKey::Name => "Nama",
                            SortKey::Modified => "Tanggal",
                            SortKey::Size => "Ukuran",
                            SortKey::Kind => "Jenis",
                        },
                        if self.sort_asc { ph::ARROW_UP } else { ph::ARROW_DOWN }
                    ))
                    .show_ui(ui, |ui| {
                        for (k, l) in [(SortKey::Name, "Nama"), (SortKey::Modified, "Tanggal diubah"), (SortKey::Size, "Ukuran"), (SortKey::Kind, "Jenis")] {
                            if ui.selectable_label(self.sort == k, l).clicked() {
                                if self.sort == k {
                                    self.sort_asc = !self.sort_asc;
                                } else {
                                    self.sort = k;
                                    self.sort_asc = true;
                                }
                            }
                        }
                    });
            });
        });
    }

    fn breadcrumb(&mut self, ui: &mut Ui, width: f32, actions: &mut Vec<Action>) {
        let crumbs: Vec<(Option<String>, String)> = {
            let mut c = vec![(None, "Brankas".to_string())];
            if let Some(v) = &self.vault {
                for e in v.breadcrumb(self.cwd.as_deref()) {
                    c.push((Some(e.id.clone()), e.name.clone()));
                }
            }
            c
        };
        Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(theme::rounding(8))
            .inner_margin(Margin::symmetric(6, 0))
            .show(ui, |ui| {
                ui.set_width(width - 14.0);
                ui.set_height(30.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.label(RichText::new(ph::LOCK_SIMPLE).color(theme::ACCENT));
                    let n = crumbs.len();
                    // Bila terlalu dalam, tampilkan hanya 4 segmen terakhir.
                    let start = n.saturating_sub(4);
                    if start > 0 {
                        ui.label(RichText::new("…").color(theme::TEXT_MUTE));
                        ui.label(RichText::new(ph::CARET_RIGHT).size(12.0).color(theme::TEXT_MUTE));
                    }
                    for (i, (id, name)) in crumbs.iter().enumerate().skip(start) {
                        let last = i == n - 1;
                        let text = RichText::new(name).color(if last { theme::TEXT } else { theme::TEXT_DIM });
                        let mut r = ui.add(egui::Button::new(if last { text.strong() } else { text }).frame(false));
                        let dropping = self.dragging.is_some() && pointer_in(ui, r.rect);
                        if dropping {
                            self.drop_target = Some(id.clone());
                            ui.painter().rect_stroke(r.rect, theme::rounding(6), Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
                        }
                        r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.clicked() && !last {
                            actions.push(Action::Navigate(id.clone()));
                        }
                        if !last {
                            ui.label(RichText::new(ph::CARET_RIGHT).size(12.0).color(theme::TEXT_MUTE));
                        }
                    }
                });
            });
    }

    // ====================================================== sidebar
    fn sidebar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            logo(ui, 34.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("NEUN").strong().size(16.0));
                ui.label(RichText::new("V A U L T").size(9.5).color(theme::ACCENT));
            });
        });
        ui.add_space(10.0);
        ui.label(RichText::new("FOLDER").size(10.5).color(theme::TEXT_MUTE));
        ui.add_space(2.0);

        let (files, folders, bytes) = self.vault.as_ref().map(|v| v.stats()).unwrap_or((0, 0, 0));

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            // --- kartu status di bawah
            Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(theme::rounding(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(ph::SHIELD_CHECK).size(18.0).color(theme::ACCENT));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(RichText::new("Terenkripsi & terkunci lokal").size(12.5).strong());
                            ui.label(RichText::new(format!("{files} file · {folders} folder · {}", util::fmt_size(bytes))).size(11.5).color(theme::TEXT_DIM));
                        });
                    });
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(format!("{}  Pengaturan", ph::GEAR)).min_size(vec2(0.0, 30.0))).clicked() {
                    self.dialog = Some(Dialog::Settings { minutes: self.settings.auto_lock_minutes });
                }
                if ui.add(egui::Button::new(ph::INFO).min_size(vec2(30.0, 30.0))).on_hover_text("Tentang").clicked() {
                    self.dialog = Some(Dialog::About);
                }
            });
            ui.add_space(8.0);

            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                let rows = self.vault.as_ref().map(|v| {
                    let mut out = vec![TreeRow {
                        id: None,
                        name: "Brankas".into(),
                        depth: 0,
                        has_kids: false,
                        open: true,
                    }];
                    push_tree(v, &self.expanded, None, 1, &mut out);
                    out
                });
                let Some(rows) = rows else { return };
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for row in &rows {
                        self.tree_row(ui, row, actions);
                    }
                });
            });
        });
    }

    fn tree_row(&mut self, ui: &mut Ui, row: &TreeRow, actions: &mut Vec<Action>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        let active = self.cwd == row.id;
        let dropping = self.dragging.as_ref().is_some_and(|d| row.id.as_ref().is_none_or(|id| !d.contains(id)))
            && pointer_in(ui, rect);
        if dropping {
            self.drop_target = Some(row.id.clone());
        }
        let bg = if dropping {
            theme::ACCENT_DIM
        } else if active {
            theme::ACCENT_SEL
        } else if resp.hovered() {
            theme::SURFACE_HI
        } else {
            Color32::TRANSPARENT
        };
        let p = ui.painter();
        p.rect_filled(rect, theme::rounding(6), bg);
        if dropping {
            p.rect_stroke(rect, theme::rounding(6), Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
        }
        let indent = if row.id.is_none() { 0.0 } else { (row.depth.saturating_sub(1)) as f32 * 14.0 + 14.0 };
        let caret_x = rect.left() + 6.0 + indent;
        if row.has_kids {
            p.text(
                Pos2::new(caret_x + 6.0, rect.center().y),
                Align2::CENTER_CENTER,
                if row.open { ph::CARET_DOWN } else { ph::CARET_RIGHT },
                FontId::proportional(12.0),
                theme::TEXT_DIM,
            );
        }
        let icon_x = caret_x + 24.0;
        let (icon, color) = if row.id.is_none() {
            (ph::VAULT, theme::ACCENT)
        } else if row.open && row.has_kids {
            (ph::FOLDER_OPEN, theme::FOLDER)
        } else {
            (ph::FOLDER, theme::FOLDER)
        };
        p.text(Pos2::new(icon_x, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(17.0), color);
        let g = fit_text(
            ui,
            &row.name,
            FontId::proportional(13.5),
            if active { Color32::WHITE } else { theme::TEXT },
            rect.right() - icon_x - 22.0,
            1,
        );
        ui.painter().galley(Pos2::new(icon_x + 14.0, rect.center().y - g.size().y / 2.0), g, theme::TEXT);

        if resp.clicked() {
            let on_caret = resp
                .interact_pointer_pos()
                .is_some_and(|pp| row.has_kids && pp.x < caret_x + 16.0);
            if on_caret {
                if let Some(id) = &row.id {
                    if row.open {
                        self.expanded.remove(id);
                    } else {
                        self.expanded.insert(id.clone());
                    }
                }
            } else {
                actions.push(Action::Navigate(row.id.clone()));
            }
        }
        if resp.double_clicked() {
            if let Some(id) = &row.id {
                if row.has_kids {
                    if row.open {
                        self.expanded.remove(id);
                    } else {
                        self.expanded.insert(id.clone());
                    }
                }
            }
        }
    }

    // =================================================== area file
    fn file_area(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let entries = self.visible_entries();
        let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
        let searching = !self.search.trim().is_empty();
        let full = ui.available_rect_before_wrap();

        // Latar: klik kosong = batal pilih; klik kanan = menu latar.
        let bg = ui.interact(full, ui.scope_id().with("bg"), Sense::click());
        if bg.clicked() {
            self.selected.clear();
        }
        bg.context_menu(|ui| {
            if ui.button(format!("{}  Tambah File…", ph::PLUS)).clicked() {
                actions.push(Action::AddFiles);
                ui.close();
            }
            if ui.button(format!("{}  Impor Folder…", ph::FOLDER_PLUS)).clicked() {
                actions.push(Action::AddFolder);
                ui.close();
            }
            if ui.button(format!("{}  Folder Baru", ph::FOLDER_SIMPLE_PLUS)).clicked() {
                actions.push(Action::NewFolder);
                ui.close();
            }
            ui.separator();
            if ui.button(format!("{}  Pilih Semua", ph::CHECKS)).clicked() {
                actions.push(Action::SelectAll);
                ui.close();
            }
        });

        if searching {
            ui.label(
                RichText::new(format!("{} hasil untuk \"{}\"", entries.len(), self.search.trim()))
                    .size(12.5)
                    .color(theme::TEXT_DIM),
            );
        }

        if entries.is_empty() {
            self.empty_state(ui, searching);
            return;
        }

        if self.settings.grid_view {
            self.grid_view(ui, &entries, &ids, searching, actions);
        } else {
            self.list_view(ui, &entries, &ids, searching, actions);
        }
    }

    fn empty_state(&mut self, ui: &mut Ui, searching: bool) {
        let rect = ui.available_rect_before_wrap();
        let c = rect.center();
        let p = ui.painter();
        p.text(
            Pos2::new(c.x, c.y - 44.0),
            Align2::CENTER_CENTER,
            if searching { ph::MAGNIFYING_GLASS } else { ph::FOLDER_DASHED },
            FontId::proportional(54.0),
            theme::TEXT_MUTE,
        );
        p.text(
            Pos2::new(c.x, c.y + 6.0),
            Align2::CENTER_CENTER,
            if searching { "Tidak ada yang cocok" } else { "Folder ini kosong" },
            FontId::proportional(18.0),
            theme::TEXT,
        );
        p.text(
            Pos2::new(c.x, c.y + 32.0),
            Align2::CENTER_CENTER,
            if searching {
                "Coba kata kunci lain."
            } else {
                "Seret file atau folder ke jendela ini, atau klik \"Tambah File\"."
            },
            FontId::proportional(13.0),
            theme::TEXT_DIM,
        );
    }

    /// Logika interaksi yang sama untuk baris daftar dan ubin grid.
    fn item_interaction(
        &mut self,
        ui: &mut Ui,
        resp: &Response,
        e: &Entry,
        idx: usize,
        ids: &[String],
        searching: bool,
        actions: &mut Vec<Action>,
    ) -> bool {
        if resp.clicked() || resp.secondary_clicked() {
            let m = ui.input(|i| i.modifiers);
            let already = self.selected.contains(&e.id);
            if resp.secondary_clicked() && already {
                // pertahankan pilihan majemuk
            } else if m.shift && self.anchor.is_some() && !resp.secondary_clicked() {
                let a = self.anchor.as_ref().and_then(|a| ids.iter().position(|i| i == a)).unwrap_or(idx);
                let (lo, hi) = (a.min(idx), a.max(idx));
                self.selected = ids[lo..=hi].to_vec();
            } else if m.command && !resp.secondary_clicked() {
                if already {
                    self.selected.retain(|s| s != &e.id);
                } else {
                    self.selected.push(e.id.clone());
                }
                self.anchor = Some(e.id.clone());
            } else {
                self.selected = vec![e.id.clone()];
                self.anchor = Some(e.id.clone());
            }
        }
        if resp.double_clicked() {
            actions.push(Action::OpenEntry(e.id.clone()));
        }
        if resp.drag_started_by(PointerButton::Primary) && !searching {
            if !self.selected.contains(&e.id) {
                self.selected = vec![e.id.clone()];
                self.anchor = Some(e.id.clone());
            }
            self.dragging = Some(self.selected.clone());
        }
        let dropping = e.is_folder()
            && self.dragging.as_ref().is_some_and(|d| !d.contains(&e.id))
            && pointer_in(ui, resp.rect);
        if dropping {
            self.drop_target = Some(Some(e.id.clone()));
        }

        let multi = self.selected.len() > 1 && self.selected.contains(&e.id);
        let sel = self.selected.clone();
        resp.context_menu(|ui| {
            let n = sel.len();
            if !multi && ui.button(format!("{}  Buka", ph::ARROW_SQUARE_OUT)).clicked() {
                actions.push(Action::OpenEntry(e.id.clone()));
                ui.close();
            }
            if searching && ui.button(format!("{}  Tampilkan di folder", ph::FOLDER_OPEN)).clicked() {
                actions.push(Action::Reveal(e.id.clone()));
                ui.close();
            }
            let label = if n > 1 { format!("{}  Ekspor {n} item…", ph::EXPORT) } else { format!("{}  Ekspor…", ph::EXPORT) };
            if ui.button(label).clicked() {
                actions.push(Action::Export(sel.clone()));
                ui.close();
            }
            if n <= 1 && ui.button(format!("{}  Ganti nama  (F2)", ph::PENCIL_SIMPLE)).clicked() {
                actions.push(Action::Rename(e.id.clone()));
                ui.close();
            }
            ui.separator();
            let del = if n > 1 { format!("{}  Hapus {n} item", ph::TRASH) } else { format!("{}  Hapus", ph::TRASH) };
            if ui.button(RichText::new(del).color(theme::DANGER)).clicked() {
                actions.push(Action::Delete(sel.clone()));
                ui.close();
            }
        });
        dropping
    }

    // -------------------------------------------------- tampilan daftar
    fn list_view(&mut self, ui: &mut Ui, entries: &[Entry], ids: &[String], searching: bool, actions: &mut Vec<Action>) {
        let w = ui.available_width();
        let show_kind = w > 640.0;
        let (date_w, kind_w, size_w) = (150.0, if show_kind { 150.0 } else { 0.0 }, 90.0);
        let pad = 16.0;

        // Header kolom
        let (hrect, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
        let size_x = hrect.right() - pad - size_w;
        let kind_x = size_x - kind_w;
        let date_x = kind_x - date_w;
        let cols: [(SortKey, &str, f32, f32); 4] = [
            (SortKey::Name, "Nama", hrect.left() + 44.0, date_x - 8.0),
            (SortKey::Modified, "Tanggal diubah", date_x, kind_x),
            (SortKey::Kind, if searching { "Lokasi" } else { "Jenis" }, kind_x, size_x),
            (SortKey::Size, "Ukuran", size_x, size_x + size_w),
        ];
        for (key, label, x0, x1) in cols {
            if x1 <= x0 {
                continue;
            }
            let r = Rect::from_min_max(Pos2::new(x0 - 4.0, hrect.top()), Pos2::new(x1, hrect.bottom()));
            let resp = ui.interact(r, ui.scope_id().with(("hdr", label)), Sense::click());
            let active = self.sort == key && !(searching && key == SortKey::Kind);
            let col = if active { theme::ACCENT } else if resp.hovered() { theme::TEXT } else { theme::TEXT_MUTE };
            let mut txt = label.to_string();
            if active {
                txt.push(' ');
                txt.push_str(if self.sort_asc { ph::CARET_UP } else { ph::CARET_DOWN });
            }
            let align = if key == SortKey::Size { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
            let pos = if key == SortKey::Size { Pos2::new(x1, hrect.center().y) } else { Pos2::new(x0, hrect.center().y) };
            ui.painter().text(pos, align, txt, FontId::proportional(12.0), col);
            if resp.clicked() && !(searching && key == SortKey::Kind) {
                if self.sort == key {
                    self.sort_asc = !self.sort_asc;
                } else {
                    self.sort = key;
                    self.sort_asc = true;
                }
            }
        }
        ui.painter().hline(hrect.x_range(), hrect.bottom(), Stroke::new(1.0, theme::BORDER));

        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, ROW_H, entries.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for idx in range {
                let e = &entries[idx];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
                let dropping = self.item_interaction(ui, &resp, e, idx, ids, searching, actions);
                let sel = self.selected.contains(&e.id);
                let being_dragged = self.dragging.as_ref().is_some_and(|d| d.contains(&e.id));
                let bg = if dropping {
                    theme::ACCENT_DIM
                } else if sel {
                    theme::ACCENT_SEL
                } else if resp.hovered() && self.dragging.is_none() {
                    theme::SURFACE
                } else {
                    Color32::TRANSPARENT
                };
                let inner = rect.shrink2(vec2(2.0, 1.0));
                let p = ui.painter();
                p.rect_filled(inner, theme::rounding(6), bg);
                if sel || dropping {
                    p.rect_stroke(
                        inner,
                        theme::rounding(6),
                        Stroke::new(1.0, if dropping { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.35) }),
                        StrokeKind::Inside,
                    );
                }
                let fade = if being_dragged { 0.45 } else { 1.0 };
                let (icon, icon_col) = self.entry_icon(e);
                p.text(
                    Pos2::new(rect.left() + 24.0, rect.center().y),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(21.0),
                    icon_col.gamma_multiply(fade),
                );
                let g = fit_text(ui, &e.name, FontId::proportional(14.0), theme::TEXT.gamma_multiply(fade), date_x - 8.0 - (rect.left() + 44.0), 1);
                ui.painter().galley(Pos2::new(rect.left() + 44.0, rect.center().y - g.size().y / 2.0), g, theme::TEXT);

                let dim = theme::TEXT_DIM.gamma_multiply(fade);
                let font = FontId::proportional(12.5);
                ui.painter().text(Pos2::new(date_x, rect.center().y), Align2::LEFT_CENTER, util::fmt_date(e.modified), font.clone(), dim);
                if show_kind {
                    let kind_txt = if searching {
                        self.location_of(e)
                    } else if e.is_folder() {
                        "Folder".to_string()
                    } else {
                        util::file_style(&e.extension()).kind.to_string()
                    };
                    let g = fit_text(ui, &kind_txt, font.clone(), dim, kind_w - 10.0, 1);
                    ui.painter().galley(Pos2::new(kind_x, rect.center().y - g.size().y / 2.0), g, dim);
                }
                if !e.is_folder() {
                    ui.painter().text(
                        Pos2::new(size_x + size_w, rect.center().y),
                        Align2::RIGHT_CENTER,
                        util::fmt_size(e.size),
                        font,
                        dim,
                    );
                }
            }
        });
    }

    pub(crate) fn entry_icon(&self, e: &Entry) -> (&'static str, Color32) {
        if e.is_folder() {
            let has = self.vault.as_ref().is_some_and(|v| !v.children(Some(&e.id)).is_empty());
            (if has { ph::FOLDER_OPEN } else { ph::FOLDER }, theme::FOLDER)
        } else {
            let s = util::file_style(&e.extension());
            (s.icon, s.color)
        }
    }

    // --------------------------------------------------- tampilan grid
    fn grid_view(&mut self, ui: &mut Ui, entries: &[Entry], ids: &[String], searching: bool, actions: &mut Vec<Action>) {
        let w = ui.available_width() - 12.0;
        let cols = ((w / TILE_W).floor() as usize).max(1);
        let rows = entries.len().div_ceil(cols);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, TILE_H, rows, |ui, range| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for r in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    for c in 0..cols {
                        let idx = r * cols + c;
                        let Some(e) = entries.get(idx) else { break };
                        let (rect, resp) = ui.allocate_exact_size(vec2(TILE_W, TILE_H), Sense::click_and_drag());
                        let dropping = self.item_interaction(ui, &resp, e, idx, ids, searching, actions);
                        let sel = self.selected.contains(&e.id);
                        let fade = if self.dragging.as_ref().is_some_and(|d| d.contains(&e.id)) { 0.45 } else { 1.0 };
                        let bg = if dropping {
                            theme::ACCENT_DIM
                        } else if sel {
                            theme::ACCENT_SEL
                        } else if resp.hovered() && self.dragging.is_none() {
                            theme::SURFACE
                        } else {
                            Color32::TRANSPARENT
                        };
                        let inner = rect.shrink(4.0);
                        ui.painter().rect_filled(inner, theme::rounding(8), bg);
                        if sel || dropping {
                            ui.painter().rect_stroke(
                                inner,
                                theme::rounding(8),
                                Stroke::new(1.0, if dropping { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.35) }),
                                StrokeKind::Inside,
                            );
                        }
                        let (icon, col) = self.entry_icon(e);
                        ui.painter().text(
                            Pos2::new(rect.center().x, rect.top() + 40.0),
                            Align2::CENTER_CENTER,
                            icon,
                            FontId::proportional(46.0),
                            col.gamma_multiply(fade),
                        );
                        let g = fit_text(ui, &e.name, FontId::proportional(12.5), theme::TEXT.gamma_multiply(fade), TILE_W - 18.0, 2);
                        let gx = rect.center().x - g.size().x / 2.0;
                        ui.painter().galley(Pos2::new(gx, rect.top() + 70.0), g, theme::TEXT);
                    }
                });
            }
        });
    }

    // ====================================================== detail
    fn details_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.label(RichText::new("DETAIL").size(10.5).color(theme::TEXT_MUTE));
        ui.add_space(6.0);
        let sel = self.selected_entries();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match sel.len() {
            0 => {
                let (files, folders, bytes) = self.vault.as_ref().map(|v| v.stats()).unwrap_or((0, 0, 0));
                let here = self.vault.as_ref().map(|v| v.children(self.cwd.as_deref()).len()).unwrap_or(0);
                let name = self
                    .cwd
                    .as_ref()
                    .and_then(|c| self.vault.as_ref().and_then(|v| v.get(c)))
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| "Brankas".into());
                ui.label(RichText::new(ph::FOLDER_OPEN).size(44.0).color(theme::FOLDER));
                ui.label(RichText::new(name).size(16.0).strong());
                ui.label(RichText::new(format!("{here} item di folder ini")).color(theme::TEXT_DIM));
                ui.add_space(12.0);
                ui.separator();
                ui.add_space(6.0);
                self.kv(ui, "Total file", &files.to_string());
                self.kv(ui, "Total folder", &folders.to_string());
                self.kv(ui, "Ukuran asli", &util::fmt_size(bytes));
                self.kv(ui, "Enkripsi", "XChaCha20-Poly1305");
                self.kv(ui, "Kunci dari password", "Argon2id");
                ui.add_space(10.0);
                ui.label(RichText::new("Pilih file untuk melihat detail dan pratinjau.").size(12.0).color(theme::TEXT_MUTE));
            }
            1 => {
                let e = &sel[0];
                let (icon, col) = self.entry_icon(e);
                ui.label(RichText::new(icon).size(44.0).color(col));
                ui.label(RichText::new(&e.name).size(15.5).strong());
                ui.add_space(6.0);
                self.preview_block(ui, e);
                ui.separator();
                ui.add_space(6.0);
                let kind = if e.is_folder() { "Folder".to_string() } else { util::file_style(&e.extension()).kind.to_string() };
                self.kv(ui, "Jenis", &kind);
                if e.is_folder() {
                    if let Some(v) = &self.vault {
                        let d = v.descendants(&e.id);
                        let f = d.iter().filter(|x| !x.is_folder()).count();
                        let total: u64 = d.iter().map(|x| x.size).sum();
                        self.kv(ui, "Isi", &format!("{f} file · {}", util::fmt_size(total)));
                    }
                } else {
                    self.kv(ui, "Ukuran", &format!("{} ({} byte)", util::fmt_size(e.size), e.size));
                }
                self.kv(ui, "Lokasi", &self.location_of(e));
                self.kv(ui, "Diubah", &util::fmt_datetime_full(e.modified));
                self.kv(ui, "Ditambahkan", &util::fmt_datetime_full(e.created));
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Button::new(format!("{}  Buka", ph::ARROW_SQUARE_OUT))).clicked() {
                        actions.push(Action::OpenEntry(e.id.clone()));
                    }
                    if ui.add(egui::Button::new(format!("{}  Ekspor", ph::EXPORT))).clicked() {
                        actions.push(Action::Export(vec![e.id.clone()]));
                    }
                });
            }
            n => {
                ui.label(RichText::new(ph::STACK).size(44.0).color(theme::ACCENT));
                ui.label(RichText::new(format!("{n} item dipilih")).size(16.0).strong());
                let total: u64 = sel.iter().map(|e| e.size).sum();
                let folders = sel.iter().filter(|e| e.is_folder()).count();
                ui.label(RichText::new(format!("{} folder · {} file", folders, n - folders)).color(theme::TEXT_DIM));
                if total > 0 {
                    ui.label(RichText::new(util::fmt_size(total)).color(theme::TEXT_DIM));
                }
                ui.add_space(10.0);
                if ui.add(egui::Button::new(format!("{}  Ekspor semua", ph::EXPORT))).clicked() {
                    actions.push(Action::Export(self.selected.clone()));
                }
            }
        });
    }

    fn kv(&self, ui: &mut Ui, k: &str, v: &str) {
        ui.label(RichText::new(k).size(11.5).color(theme::TEXT_MUTE));
        ui.label(RichText::new(v).size(13.0));
        ui.add_space(4.0);
    }

    fn preview_block(&mut self, ui: &mut Ui, e: &Entry) {
        if e.is_folder() || !util::is_image_ext(&e.extension()) {
            return;
        }
        if e.size > PREVIEW_MAX {
            ui.label(RichText::new("Pratinjau dilewati (file > 8 MB).").size(12.0).color(theme::TEXT_MUTE));
            ui.add_space(6.0);
            return;
        }
        if self.preview.as_ref().is_none_or(|p| p.id != e.id) {
            let loaded = self.vault.as_ref().map(|v| {
                jobs::decrypt_to_memory(&v.file_key(), &v.store(), &e.blob, PREVIEW_MAX)
            });
            let mut pv = Preview { id: e.id.clone(), tex: None, err: None };
            match loaded {
                Some(Ok(mut bytes)) => {
                    match image::load_from_memory(&bytes) {
                        Ok(img) => {
                            let rgba = img.thumbnail(900, 900).to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let ci = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                            pv.tex = Some(self.ctx.load_texture(format!("preview-{}", e.id), ci, egui::TextureOptions::LINEAR));
                        }
                        Err(err) => pv.err = Some(err.to_string()),
                    }
                    zeroize::Zeroize::zeroize(&mut bytes);
                }
                Some(Err(err)) => pv.err = Some(err),
                None => {}
            }
            self.preview = Some(pv);
        }
        if let Some(pv) = &self.preview {
            if let Some(tex) = &pv.tex {
                let max_w = ui.available_width();
                let sz = tex.resolution_vec2();
                let scale = (max_w / sz.x).min(240.0 / sz.y).min(1.0);
                ui.add(egui::Image::new(tex).fit_to_exact_size(sz * scale).corner_radius(8.0));
            } else if let Some(err) = &pv.err {
                ui.label(RichText::new(format!("Pratinjau gagal: {err}")).size(12.0).color(theme::TEXT_MUTE));
            }
            ui.add_space(8.0);
        }
    }

    // ================================================== status bar
    fn status_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let count = self.visible_entries().len();
        let sel = self.selected_entries();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{count} item")).size(12.0).color(theme::TEXT_DIM));
            if !sel.is_empty() {
                let total: u64 = sel.iter().map(|e| e.size).sum();
                ui.label(RichText::new("·").color(theme::TEXT_MUTE));
                ui.label(
                    RichText::new(format!(
                        "{} dipilih{}",
                        sel.len(),
                        if total > 0 { format!(" ({})", util::fmt_size(total)) } else { String::new() }
                    ))
                    .size(12.0)
                    .color(theme::TEXT_DIM),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(ph::ARROWS_CLOCKWISE).on_hover_text("Segarkan dari folder sinkron").clicked() {
                    actions.push(Action::Refresh);
                }
                let (nw, nc) = (self.warnings().len(), self.vault.as_ref().map(|v| v.conflict_count()).unwrap_or(0));
                if nw + nc > 0 {
                    let txt = format!("{}  {}", ph::WARNING, if nc > 0 { format!("{nc} konflik") } else { format!("{nw} catatan sinkron") });
                    if ui.add(egui::Button::new(RichText::new(txt).size(12.0).color(theme::WARN)).frame(false)).clicked() {
                        self.dialog = Some(crate::app::Dialog::SyncInfo);
                    }
                }
                if !self.open_files.is_empty() {
                    let n = self.open_files.len();
                    ui.label(
                        RichText::new(format!("{}  {n} file terbuka (salinan sementara)", ph::WARNING_CIRCLE))
                            .size(12.0)
                            .color(theme::WARN),
                    )
                    .on_hover_text("File yang dibuka didekripsi sementara. Dihapus saat brankas dikunci atau aplikasi ditutup.");
                }
                if let Some(ns) = &self.network_state {
                    if ns.is_connected() {
                        let pc = ns.peer_count();
                        let syncing = if ns.is_syncing() { " (sinkron)" } else { "" };
                        ui.label(
                            RichText::new(format!("{}  {} teman{syncing}", ph::LINK, pc))
                                .size(12.0)
                                .color(theme::ACCENT),
                        );
                    } else if self.settings.network_enabled {
                        ui.label(
                            RichText::new(format!("{}  jaringan: terputus", ph::LINK_BREAK))
                                .size(12.0)
                                .color(theme::TEXT_MUTE),
                        );
                    }
                }
                for j in self.jobs.iter().rev() {
                    if ui.small_button(ph::X).on_hover_text("Batalkan").clicked() {
                        actions.push(Action::CancelJob(j.id));
                    }
                    ui.add(
                        egui::ProgressBar::new(j.progress.fraction())
                            .desired_width(160.0)
                            .fill(theme::ACCENT)
                            .show_percentage(),
                    );
                    ui.label(RichText::new(&j.title).size(12.0).color(theme::TEXT_DIM));
                }
            });
        });
    }

    // =============================================== lapisan overlay
    fn drag_ghost(&mut self, ctx: &egui::Context) {
        let Some(ids) = &self.dragging else { return };
        let Some(pos) = ctx.pointer_hover_pos() else { return };
        let label = if ids.len() == 1 {
            self.vault.as_ref().and_then(|v| v.get(&ids[0])).map(|e| e.name.clone()).unwrap_or_default()
        } else {
            format!("{} item", ids.len())
        };
        egui::Area::new(egui::Id::unique("drag-ghost"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + vec2(14.0, 14.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::SURFACE_HI)
                    .stroke(Stroke::new(1.0, theme::ACCENT))
                    .corner_radius(theme::rounding(8))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(RichText::new(format!("{}  {label}", ph::ARROWS_OUT_CARDINAL)).size(12.5));
                    });
            });
    }

    fn external_drop_overlay(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let rect = ctx.content_rect();
        egui::Area::new(egui::Id::unique("drop-overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .interactable(false)
            .show(ctx, |ui| {
                let p = ui.painter();
                p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(6, 20, 14, 225));
                p.rect_stroke(rect.shrink(18.0), theme::rounding(18), Stroke::new(2.0, theme::ACCENT), StrokeKind::Inside);
                p.text(
                    rect.center() - vec2(0.0, 24.0),
                    Align2::CENTER_CENTER,
                    ph::LOCK_KEY,
                    FontId::proportional(64.0),
                    theme::ACCENT,
                );
                p.text(
                    rect.center() + vec2(0.0, 30.0),
                    Align2::CENTER_CENTER,
                    "Lepaskan untuk mengenkripsi dan menyimpan di brankas",
                    FontId::proportional(20.0),
                    theme::TEXT,
                );
            });
    }

    pub fn draw_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -48.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for t in &self.toasts {
                    let (icon, col) = match t.kind {
                        ToastKind::Ok => (ph::CHECK_CIRCLE, theme::ACCENT),
                        ToastKind::Info => (ph::INFO, Color32::from_rgb(0x60, 0xa5, 0xfa)),
                        ToastKind::Error => (ph::WARNING_CIRCLE, theme::DANGER),
                    };
                    Frame::new()
                        .fill(theme::SURFACE_HI)
                        .stroke(Stroke::new(1.0, col.gamma_multiply(0.6)))
                        .corner_radius(theme::rounding(10))
                        .inner_margin(Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(icon).size(16.0).color(col));
                                ui.label(RichText::new(&t.text).size(13.0));
                            });
                        });
                }
            });
    }
}
