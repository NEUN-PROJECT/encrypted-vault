// Di Windows (release) jangan munculkan jendela konsol hitam.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    neun_vault::run_desktop()
}
