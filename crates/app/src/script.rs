//! Fonts for the scripts that chatters write in.

use gpui::{Font, FontFallbacks, Pixels, TextRun, Window, black};

/// Languages whose scripts most fonts lack.
#[cfg(target_os = "linux")]
const LANGUAGES: [&str; 14] =
    ["ja", "zh-cn", "zh-tw", "ko", "ru", "el", "th", "ar", "he", "hi", "bn", "ta", "ka", "hy"];

/// Names a font for each script. Without them, GPUI searches all installed fonts in the middle of a frame.
///
/// With 25,000 fonts installed, that took up to 277 ms for one message in Japanese.
#[cfg(target_os = "linux")]
pub fn fallback_fonts() -> FontFallbacks {
    let mut fonts: Vec<String> = Vec::new();
    for language in LANGUAGES {
        let pattern = format!("sans:lang={language}");
        let found = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", &pattern]).output();
        let font = found.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
        if !font.is_empty() && !fonts.contains(&font) {
            fonts.push(font);
        }
    }
    FontFallbacks::from_fonts(fonts)
}

/// Names fonts that come with macOS.
#[cfg(target_os = "macos")]
pub fn fallback_fonts() -> FontFallbacks {
    let fonts = ["Hiragino Sans", "PingFang SC", "Apple SD Gothic Neo", "Thonburi", "Geeza Pro", "Arial Hebrew"];
    FontFallbacks::from_fonts(fonts.map(str::to_owned).to_vec())
}

/// A few letters of each script, and an emoji.
const SAMPLE: &str = "日本語 汉字 漢字 한국어 Русский Ελλάς ไทย عربي עברית हिन्दी বাংলা தமிழ் ქართული Հայերեն 🎉";

/// Draws letters of every script once, so that no message has to wait for its font.
pub fn warm_up(fonts: [&Font; 2], size: Pixels, window: &Window) {
    for font in fonts {
        let run = TextRun {
            len: SAMPLE.len(),
            font: font.clone(),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(SAMPLE.into(), size, &[run], None);
    }
}
