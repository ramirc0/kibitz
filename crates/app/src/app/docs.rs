//! Writes the docs in `docs`, and checks that they say what the program does.
//!
//! The pages are in `crates/app/docs/pages`. `UPDATE_DOCS=1 cargo test -p app docs` writes them again.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use clap::CommandFactory;
use gpui::Rgba;

use super::command_line::matching_commands;
use crate::filter::Filters;
use crate::keys::{Command, GROUPS, Keys};
use crate::record::State;
use crate::scheme::Scheme;
use crate::settings::{
    self, AS_THE_LAYOUT, AS_THE_THEME, BADGE_SIZE, CHAT_OPACITY, CHAT_WIDTH, CLIENT, EMOTE_SIZE, Kind, PAGES, ROW_GAP,
    Setting, Settings, TEXT_SIZE,
};
use crate::shell::{OpenTab, Recording, RoomLeft, RunningRecording, Status};

/// The pages in the order of the menu: their files and titles.
const MENU: [(&str, &str); 7] = [
    ("index", "Start"),
    ("guide", "Guide"),
    ("settings", "Settings"),
    ("keys", "Keys and commands"),
    ("shell", "Shell"),
    ("looks", "Layouts and themes"),
    ("schemes", "Color schemes"),
];

/// What the name of an option leaves open.
const NOTES: [(&str, &str); 8] = [
    ("keys.timeout", "How long a started sequence waits for its next key. With 0, it waits forever."),
    ("layout.very-wide", "From 2.4 times as wide as tall."),
    ("layout.small", "Narrower than 800 px."),
    ("chat.history", "Asks a service that is not part of Twitch."),
    ("video.preload", "Each one loads at 360p, about 0.7 Mbps."),
    ("video.low-latency", "4 s behind. Most ad breaks then stop the picture."),
    ("recording.min-free", "Counts whoever fills the disk."),
    ("window.keep-running", "Called “Keep running when closed” on a Mac."),
];

/// What the words of the command line do that are no command of a key.
const WORDS: [(&str, &str); 5] = [
    ("close-window", "Close the window"),
    ("open CHANNEL", "Go to a channel"),
    ("quit", "Quit"),
    ("reload", "Read the files again"),
    ("website-token", "Paste the token of the website"),
];

fn folder(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn code(text: &str) -> String {
    format!("<code>{}</code>", escaped(text))
}

/// Text from the program, with what stands between backticks as code.
fn prose(text: &str) -> String {
    let pieces = escaped(text);
    let pieces = pieces.split('`').enumerate();
    pieces
        .map(|(place, piece)| if place % 2 == 1 { format!("<code>{piece}</code>") } else { piece.to_owned() })
        .collect()
}

fn table(head: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> String {
    let mut text = String::from("<div class=\"table\"><table>\n<tr>");
    head.iter().for_each(|cell| text.push_str(&format!("<th>{cell}</th>")));
    text.push_str("</tr>\n");
    for row in rows {
        let cells: String = row.iter().map(|cell| format!("<td>{cell}</td>")).collect();
        let _ = writeln!(text, "<tr>{cells}</tr>");
    }
    text + "</table></div>\n"
}

/// The values that an option can have, and the usual one.
fn values(setting: &Setting) -> (String, String) {
    let amount =
        |amount: f64, unit: &str| if unit.is_empty() { amount.to_string() } else { format!("{amount} {unit}") };
    match setting.kind {
        Kind::Switch(is_on) => ("on, off".to_owned(), if is_on { "on" } else { "off" }.to_owned()),
        Kind::Choice(usual, words) => {
            let words = if words.is_empty() { vec!["any theme or layout"] } else { words.to_vec() };
            let words = if setting.path.starts_with("layout.") && setting.path != "layout.status-line" {
                [vec!["any layout"], words.into_iter().filter(|word| *word == "the same").collect()].concat()
            } else if setting.path.starts_with("theme.") {
                [vec!["any theme"], words.into_iter().filter(|word| *word == "the same").collect()].concat()
            } else {
                words
            };
            (words.join(", "), usual.to_owned())
        }
        Kind::Amount(usual, unit, [least, most, _]) => {
            let usual = match setting.path {
                path if path == CHAT_WIDTH.path => AS_THE_LAYOUT.to_owned(),
                path if [&TEXT_SIZE, &EMOTE_SIZE, &ROW_GAP, &BADGE_SIZE, &CHAT_OPACITY]
                    .iter()
                    .any(|s| s.path == path) =>
                {
                    AS_THE_THEME.to_owned()
                }
                path => {
                    assert!((least..=most).contains(&usual), "{path} starts outside of its range");
                    amount(usual, unit)
                }
            };
            (format!("{least} to {}", amount(most, unit)), usual)
        }
        Kind::Text(_) if setting.path == CLIENT.path => ("text".to_owned(), String::new()),
        Kind::Text(usual) => ("text".to_owned(), usual.to_owned()),
        Kind::Words(usual) => ("any number of words".to_owned(), usual.join(", ")),
    }
}

fn settings_tables() -> String {
    let mut text = String::new();
    for (page, headings) in PAGES.iter().filter(|(_, headings)| !headings.is_empty()) {
        let _ = writeln!(text, "<h2 id=\"{}\">{page}</h2>", page.to_lowercase());
        for (heading, settings) in *headings {
            if !heading.is_empty() {
                let _ = writeln!(text, "<h3>{heading}</h3>");
            }
            let rows = settings.iter().map(|setting| {
                let (values, usual) = values(setting);
                let note = NOTES.iter().find(|(path, _)| *path == setting.path);
                let note = note.map_or(String::new(), |(_, note)| format!("<small>{note}</small>"));
                let advanced = if setting.is_advanced { " <span class=\"tag\">advanced</span>" } else { "" };
                vec![
                    format!("{}{advanced}{note}", escaped(setting.name)),
                    code(setting.path),
                    escaped(&values),
                    escaped(&usual),
                ]
            });
            text += &table(&["Setting", "In the file", "Values", "Default"], rows);
        }
    }
    text
}

fn keys(preset: &str) -> Keys {
    let text = fs::read_to_string(folder("files/keys").join(format!("{preset}.kdl"))).expect("a key file");
    Keys::read(&text).expect("keys")
}

fn command_tables() -> String {
    let (vim, twitch) = (keys("vim"), keys("twitch"));
    let row = |command: &Command| {
        let typed = |keys: &Keys| {
            keys.keys_for(command).map(|keys| format!("<kbd>{}</kbd>", escaped(&keys))).collect::<Vec<_>>().join(" ")
        };
        vec![escaped(&command.does()), typed(&vim), typed(&twitch), code(&command.name())]
    };
    let head = ["", "Vim", "Twitch", "Command"];
    let mut text = String::new();
    for (group, commands) in GROUPS {
        let _ = writeln!(text, "<h3>{group}</h3>\n{}", table(&head, commands.iter().map(row)));
    }
    let listed: BTreeSet<String> = GROUPS.iter().flat_map(|(_, commands)| *commands).map(Command::name).collect();
    let others = Command::names().filter(|name| *name != "nothing" && !listed.contains(*name));
    let others = others.filter_map(Command::named).map(|command| row(&command));
    text + "<h3>More</h3>\n" + &table(&head, others)
}

/// The words after `:` that are neither the command of a key nor an option.
fn words() -> String {
    let is_known = |name: &str| Command::names().any(|command| command == name);
    let words = matching_commands("")
        .into_iter()
        .filter(|name| !is_known(name) && settings::all().all(|setting| setting.path != name.as_ref()));
    let rows = words.map(|word| {
        let (line, does) = WORDS
            .iter()
            .find(|(line, _)| line.split(' ').next() == Some(word.as_ref()))
            .unwrap_or_else(|| panic!("WORDS says nothing about {word}"));
        vec![code(&format!(":{line}")), (*does).to_owned()]
    });
    let more = [
        (":SETTING VALUE", "Change a setting, such as <code>:chat.width 400</code>"),
        (":layout NAME", "Use a layout"),
    ];
    table(&["Line", ""], rows.chain(more.map(|(line, does)| vec![code(line), does.to_owned()])))
}

fn shell_tables() -> String {
    let app = crate::Arguments::command();
    let options = |command: &clap::Command| {
        let shown = command.get_arguments().filter(|argument| !argument.is_hide_set() && argument.get_id() != "help");
        let rows: Vec<_> = shown
            .map(|argument| {
                let value = argument.get_id().as_str().to_uppercase();
                let name = match argument.get_long() {
                    Some(long) if argument.get_action().takes_values() => format!("--{long} {value}"),
                    Some(long) => format!("--{long}"),
                    None => value,
                };
                vec![code(&name), prose(&argument.get_help().map(ToString::to_string).unwrap_or_default())]
            })
            .collect();
        if rows.is_empty() { String::new() } else { table(&["", ""], rows) }
    };
    let name = env!("CARGO_PKG_NAME");
    let mut text = format!("<h2 id=\"app\"><code>{name} [CHANNELS]</code></h2>\n{}", options(&app));
    for command in app.get_subcommands().filter(|command| command.get_name() != "help") {
        let about = prose(&command.get_about().map(ToString::to_string).unwrap_or_default());
        let _ = writeln!(text, "<h2 id=\"{0}\"><code>{name} {0}</code></h2>\n<p>{about}.</p>", command.get_name());
        text += &options(command);
    }
    text
}

fn json(value: &impl serde::Serialize) -> String {
    format!("<pre>{}</pre>\n", escaped(&serde_json::to_string_pretty(value).expect("JSON")))
}

fn recordings_json() -> String {
    json(&[Recording {
        channel: "nightferry".to_owned(),
        started: "2026-12-27T20:04:00-05:00".parse::<chrono::DateTime<chrono::Utc>>().expect("a time").into(),
        seconds: 5421.0,
        bytes: 5_640_000_000,
        title: "Seahorse valley, the long way".to_owned(),
        categories: vec!["Science & Technology".to_owned()],
        folder: "/home/viewer/Videos/recordings/01798419840000000 nightferry".into(),
        mp4: None,
        running: false,
        kept: true,
    }])
}

fn status_json() -> String {
    json(&Status {
        running: true,
        window: true,
        watching: Some("nightferry".to_owned()),
        tabs: vec![OpenTab {
            channel: "nightferry".to_owned(),
            is_recording: false,
            live: true,
            title: "Zooming until the numbers run out".to_owned(),
            category: "Science & Technology".to_owned(),
            viewers: 2841,
        }],
        recording: vec![RunningRecording {
            channel: "nightferry".to_owned(),
            state: State::Running,
            seconds: 612.0,
            bytes: 636_000_000,
            bytes_per_second: 1_040_000,
        }],
        room: Some(RoomLeft { used: 42_000_000_000, free: 180_000_000_000, left: 58_000_000_000 }),
    })
}

/// The files in a folder that ships, with what their first line says.
fn shipped(kind: &str) -> Vec<(String, String)> {
    let files = fs::read_dir(folder("files").join(kind)).expect("a folder").map(|file| file.expect("a file").path());
    let mut files: Vec<PathBuf> = files.collect();
    files.sort();
    files
        .iter()
        .map(|file| {
            let text = fs::read_to_string(file).expect("a file");
            let about =
                text.lines().next().and_then(|line| line.strip_prefix("// ")).expect("a first line that says why");
            (file.file_stem().expect("a name").to_string_lossy().into_owned(), about.to_owned())
        })
        .collect()
}

fn gallery(kind: &str, pictures: &str) -> String {
    let mut text = String::from("<div class=\"gallery\">\n");
    for (name, about) in shipped(kind) {
        let picture = match name.as_str() {
            "strip" => "watching".to_owned(),
            "quiet" => "layout-rail".to_owned(),
            _ => format!("{pictures}-{name}"),
        };
        let _ = writeln!(
            text,
            "<figure><a href=\"pictures/{picture}.webp\"><img src=\"pictures/{picture}.webp\" alt=\"{name}\" loading=\"lazy\"></a>\
             <figcaption><b>{name}</b> {about}</figcaption></figure>"
        );
    }
    text + "</div>\n"
}

fn shipped_file(path: &str) -> String {
    format!("<pre>{}</pre>\n", escaped(&fs::read_to_string(folder("files").join(path)).expect("a file")))
}

/// All color schemes, with the colors that the app takes from them for areas, text and accents.
fn schemes() -> String {
    let rows = Scheme::names().map(|name| {
        let Scheme(colors) = Scheme::open(name).expect("a scheme");
        let swatches: String = [0, 5, 8, 10, 11, 13, 14]
            .map(|place: usize| {
                let Rgba { r, g, b, .. } = colors[place].into();
                let [r, g, b] = [r, g, b].map(|part| (part * 255.0).round() as u8);
                format!("<i style=\"background:#{r:02x}{g:02x}{b:02x}\"></i>")
            })
            .concat();
        format!("<li>{swatches}<code>{name}</code></li>\n")
    });
    format!("<ul class=\"schemes\">\n{}</ul>\n", rows.collect::<String>())
}

/// What a place in a page is called, and what makes its text.
type Made = (&'static str, fn() -> String);

/// A page with its frame and everything that comes from the program.
fn page(file: &str, title: &str) -> String {
    let body = fs::read_to_string(folder("docs/pages").join(format!("{file}.html"))).expect("a page");
    let mut menu = String::new();
    for (other, name) in MENU {
        let current = if other == file { " aria-current=\"page\"" } else { "" };
        let _ = write!(menu, "<a href=\"{other}.html\"{current}>{name}</a>");
    }
    let made: [Made; 13] = [
        ("app", || env!("CARGO_PKG_NAME").to_owned()),
        ("settings", settings_tables),
        ("keys", command_tables),
        ("words", words),
        ("shell", shell_tables),
        ("status-json", status_json),
        ("recordings-json", recordings_json),
        ("layouts", || gallery("layouts", "layout")),
        ("themes", || gallery("themes", "theme")),
        ("layout-file", || shipped_file("layouts/strip.kdl")),
        ("theme-file", || shipped_file("themes/quiet.kdl")),
        ("schemes", schemes),
        ("scheme-count", || Scheme::names().count().to_string()),
    ];
    let mut text = format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{title} · {{{{app}}}}</title>\n\
         <link rel=\"stylesheet\" href=\"style.css\">\n<nav>{menu}</nav>\n<main>\n<h1>{title}</h1>\n{body}</main>\n</html>\n"
    );
    for (name, make) in made {
        let place = format!("{{{{{name}}}}}");
        if text.contains(&place) {
            text = text.replace(&place, &make());
        }
    }
    text
}

fn pages() -> impl Iterator<Item = (PathBuf, String)> {
    MENU.iter().map(|(file, title)| (folder("../../docs").join(format!("{file}.html")), page(file, title)))
}

/// The values of an attribute, such as `src`, in a page.
fn attributes<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    text.split(&format!(" {name}=\"")).skip(1).filter_map(|rest| rest.split('"').next()).collect()
}

/// The site shows what settings are called on Linux.
#[cfg(target_os = "linux")]
#[test]
fn the_docs_are_up_to_date() {
    let is_update = std::env::var_os("UPDATE_DOCS").is_some();
    for (path, text) in pages() {
        if is_update {
            fs::write(&path, text).expect("a page");
        } else {
            let is_same = fs::read_to_string(&path).is_ok_and(|written| written == text);
            assert!(is_same, "{} is old: UPDATE_DOCS=1 cargo test -p app docs", path.display());
        }
    }
}

#[test]
fn every_link_and_picture_in_the_docs_exists() {
    for (path, text) in pages() {
        let page = path.display();
        assert!(!text.contains("{{") && !text.contains('—'), "{page}");
        assert_eq!(attributes(&text, "src").len(), attributes(&text, "alt").len(), "{page}");
        let links = attributes(&text, "src").into_iter().chain(attributes(&text, "href"));
        for link in links.filter(|link| !link.starts_with("https://")) {
            let (file, anchor) = link.split_once('#').unwrap_or((link, ""));
            let file = if file.is_empty() { path.clone() } else { path.with_file_name(file) };
            assert!(file.exists(), "{page}: {link}");
            if !anchor.is_empty() {
                let target = pages().find(|(other, _)| *other == file).map(|(_, text)| text).unwrap_or_default();
                assert!(attributes(&target, "id").contains(&anchor), "{page}: {link}");
            }
        }
    }
}

#[test]
fn every_example_in_the_docs_can_be_read() {
    let mut count = 0;
    for (path, text) in pages() {
        for example in text.split("<pre data-reads=\"").skip(1) {
            let (kind, rest) = example.split_once("\">").expect("a kind");
            let file = rest.split("</pre>").next().unwrap_or_default();
            let file = file.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            let mistake = match kind {
                "settings" => Settings::read(&file).err(),
                "filters" => Filters::read(&file).err(),
                "keys" => Keys::read(&file).err(),
                _ => panic!("{kind} is no kind of file"),
            };
            assert!(
                mistake.is_none(),
                "{}: {}",
                path.display(),
                mistake.map(|mistake| mistake.problem).unwrap_or_default()
            );
            count += 1;
        }
    }
    assert_eq!(count, 3);
}
