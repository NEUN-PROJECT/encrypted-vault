//! Format tampilan: ukuran, tanggal, jenis file.

use chrono::{DateTime, Datelike, Local, TimeZone};
use eframe::egui::Color32;
use egui_phosphor::regular as ph;

pub fn fmt_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

const BULAN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];

pub fn fmt_date(ts: i64) -> String {
    let Some(dt) = Local.timestamp_opt(ts, 0).single() else {
        return "-".into();
    };
    let today = Local::now().date_naive();
    let d = dt.date_naive();
    let hm = dt.format("%H:%M");
    if d == today {
        format!("Hari ini {hm}")
    } else if today.pred_opt() == Some(d) {
        format!("Kemarin {hm}")
    } else {
        format!("{} {} {} {hm}", d.day(), BULAN[d.month0() as usize], d.year())
    }
}

pub fn fmt_datetime_full(ts: i64) -> String {
    let dt: Option<DateTime<Local>> = Local.timestamp_opt(ts, 0).single();
    dt.map(|d| d.format("%d-%m-%Y %H:%M:%S").to_string()).unwrap_or_else(|| "-".into())
}

pub struct FileStyle {
    pub icon: &'static str,
    pub color: Color32,
    pub kind: &'static str,
}

pub fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
}

pub fn file_style(ext: &str) -> FileStyle {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tif" | "tiff" => {
            FileStyle { icon: ph::FILE_IMAGE, color: c(0xa7, 0x8b, 0xfa), kind: "Gambar" }
        }
        "pdf" => FileStyle { icon: ph::FILE_PDF, color: c(0xf8, 0x71, 0x71), kind: "Dokumen PDF" },
        "doc" | "docx" | "odt" | "rtf" => {
            FileStyle { icon: ph::FILE_DOC, color: c(0x60, 0xa5, 0xfa), kind: "Dokumen Word" }
        }
        "txt" | "md" | "log" => FileStyle { icon: ph::FILE_TEXT, color: c(0x93, 0xc5, 0xfd), kind: "Teks" },
        "xls" | "xlsx" | "csv" | "ods" => {
            FileStyle { icon: ph::FILE_XLS, color: c(0x4a, 0xde, 0x80), kind: "Spreadsheet" }
        }
        "ppt" | "pptx" | "odp" => {
            FileStyle { icon: ph::FILE_PPT, color: c(0xfb, 0x92, 0x3c), kind: "Presentasi" }
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" => {
            FileStyle { icon: ph::FILE_ZIP, color: c(0xfb, 0xbf, 0x24), kind: "Arsip" }
        }
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => {
            FileStyle { icon: ph::FILE_AUDIO, color: c(0xf4, 0x72, 0xb6), kind: "Audio" }
        }
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" => {
            FileStyle { icon: ph::FILE_VIDEO, color: c(0xfb, 0x71, 0x85), kind: "Video" }
        }
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "json" | "html" | "css" | "c" | "cpp" | "h" | "java"
        | "toml" | "yaml" | "yml" | "go" | "sh" | "sql" => {
            FileStyle { icon: ph::FILE_CODE, color: c(0x22, 0xd3, 0xee), kind: "Kode" }
        }
        "exe" | "msi" | "bat" => FileStyle { icon: ph::CUBE, color: c(0x94, 0xa3, 0xb8), kind: "Aplikasi" },
        _ => FileStyle { icon: ph::FILE, color: c(0x9c, 0xa3, 0xaf), kind: "File" },
    }
}

/// Skor kekuatan password sederhana 0..=4 (panjang + variasi karakter).
pub fn password_strength(p: &str) -> (u8, &'static str) {
    let len = p.chars().count();
    let classes = [
        p.chars().any(|c| c.is_lowercase()),
        p.chars().any(|c| c.is_uppercase()),
        p.chars().any(|c| c.is_ascii_digit()),
        p.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|x| **x)
    .count();
    let mut score = 0u8;
    if len >= 8 {
        score += 1;
    }
    if len >= 12 {
        score += 1;
    }
    if classes >= 3 {
        score += 1;
    }
    if len >= 16 || (len >= 12 && classes == 4) {
        score += 1;
    }
    if len < 8 {
        score = 0;
    }
    (
        score,
        match score {
            0 => "Terlalu pendek",
            1 => "Lemah",
            2 => "Cukup",
            3 => "Kuat",
            _ => "Sangat kuat",
        },
    )
}

/// Potong teks dengan "…" agar muat di `max_w` piksel pada ukuran huruf `size`.
pub fn ellipsize_for(ui: &eframe::egui::Ui, text: &str, size: f32, max_w: f32) -> String {
    use eframe::egui::{FontId, TextWrapMode};
    let font = FontId::proportional(size);
    let width = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), eframe::egui::Color32::WHITE).size().x;
    let _ = TextWrapMode::Extend;
    if width(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&cand) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}
