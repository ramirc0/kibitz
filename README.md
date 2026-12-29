# Kibitz

A Twitch client for the keyboard.

![A channel with its chat and the list of open channels](docs/pictures/watching.webp)

## Description

Open channels stay loaded in the background, so changing between them is instant. Kibitz plays the stream, shows chat, rewinds, cuts clips and records. Before the disk is full, recording stops or the oldest recordings go.

The keys follow Vim or Twitch. Settings, keys, filters, layouts and themes are text files.

## Getting Started

### Dependencies

* Linux with Wayland, or macOS
* Rust
* FFmpeg 9 with its headers
* libclang and pkg-config

### Installing

```sh
cargo build --release
```

The program is `target/release/kibitz`.

### Executing program

```sh
kibitz CHANNEL CHANNEL
```

Without a channel, it opens those of last time.

## Help

Press `?` in the app for all keys. `kibitz --help` lists the commands for a shell.

The [docs](docs/index.html) cover the settings, the files and recording.

## Authors

Christian Ramirez

## License

This project is licensed under the MIT License. See [LICENSE](LICENSE).

## Acknowledgments

* [Other Place](https://github.com/serumtoxin/other-place), whose Twitch and player crates Kibitz uses
* [GPUI](https://gpui.rs)
* [Lucide](https://lucide.dev), for the icons
* [Twemoji](https://github.com/jdecked/twemoji), for the emoji
* [Tinted Theming](https://github.com/tinted-theming/schemes), for the color schemes
