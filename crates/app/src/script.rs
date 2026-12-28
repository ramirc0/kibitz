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
    let searches = LANGUAGES.map(|language| std::thread::spawn(move || font_for(language)));
    let mut fonts: Vec<String> = Vec::new();
    for font in searches.into_iter().filter_map(|search| search.join().ok().flatten()) {
        if !fonts.contains(&font) {
            fonts.push(font);
        }
    }
    FontFallbacks::from_fonts(fonts)
}

/// Asks fontconfig for the closest font in regular weight that knows a language.
///
/// GPUI draws a variable font in the weight that its file starts with, which is often the thinnest one. Such fonts
/// come only when there is no other.
#[cfg(target_os = "linux")]
fn font_for(language: &str) -> Option<String> {
    let format = "%{index}\t%{weight}\t%{lang}\t%{family[0]}\n";
    let arguments = ["-s", "-f", format, &format!("sans:lang={language}")];
    let found = std::process::Command::new("fc-match").args(arguments).output().ok()?;
    let found = String::from_utf8_lossy(&found.stdout);
    let fonts = || found.lines().filter_map(|font| font.split('\t').collect::<Vec<_>>().try_into().ok());
    let is_static = |[index, weight, languages, _]: &[&str; 4]| {
        // The numbers of instances of a variable font start here.
        index.parse().is_ok_and(|index: u32| index < 0x10000)
            && *weight == "80"
            && languages.split('|').any(|known| known == language)
    };
    fonts().find(is_static).or_else(|| fonts().next()).map(|[_, _, _, family]| family.to_owned())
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
