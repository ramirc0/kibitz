//! Emoji inside words, and the images of Twemoji that show them.

use gpui::SharedString;
use unicode_segmentation::UnicodeSegmentation;

use crate::chat::Piece;

/// Where the images are.
const TWEMOJI: &str = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.3/assets/72x72";

/// Joins several emoji into one.
const JOINER: char = '\u{200d}';

/// Asks for the colorful form of a sign.
const COLORFUL: char = '\u{fe0f}';

/// Whether a word has an emoji in it.
pub fn is_in(word: &str) -> bool {
    !word.is_ascii() && word.graphemes(true).any(|sign| emojis::get(sign).is_some())
}

/// Takes a word apart into its emoji and the text around them.
pub fn apart(word: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    for sign in word.graphemes(true) {
        let Some(emoji) = emojis::get(sign) else {
            text.push_str(sign);
            continue;
        };
        if !text.is_empty() {
            pieces.push(Piece::Word(std::mem::take(&mut text).into()));
        }
        pieces.push(Piece::Emoji { text: sign.to_owned().into(), url: address(emoji) });
    }
    if !text.is_empty() {
        pieces.push(Piece::Word(text.into()));
    }
    pieces
}

/// The image of an emoji. Its name consists of the code points. Many senders leave some of them out.
fn address(emoji: &emojis::Emoji) -> SharedString {
    let emoji = emoji.as_str();
    let is_joined = emoji.contains(JOINER);
    let points = emoji.chars().filter(|sign| is_joined || *sign != COLORFUL).map(|sign| format!("{:x}", sign as u32));
    format!("{TWEMOJI}/{}.png", points.collect::<Vec<_>>().join("-")).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_leave_their_words() {
        assert!(!is_in("Straße") && !is_in("#1") && is_in("gg🎉"));
        let texts: Vec<_> = apart("gg👍🏽!❤️")
            .into_iter()
            .map(|piece| match piece {
                Piece::Emoji { text, .. } => format!("<{text}>"),
                Piece::Word(text) => text.to_string(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(texts, ["gg", "<👍🏽>", "!", "<❤️>"]);
    }

    #[test]
    fn an_image_is_named_after_the_code_points() {
        let name = |sign| {
            let emoji = emojis::get(sign).expect("an emoji");
            address(emoji).rsplit_once('/').expect("a path").1.to_owned()
        };
        assert_eq!(name("❤️"), "2764.png");
        assert_eq!(name("👍🏽"), "1f44d-1f3fd.png");
        assert_eq!(name("❤️‍🔥"), "2764-fe0f-200d-1f525.png");
        assert_eq!(name("❤\u{200d}🔥"), "2764-fe0f-200d-1f525.png");
    }
}
