# Kibitz

A Twitch client for the keyboard.

![A channel with its chat and the list of open channels](docs/pictures/watching.webp)

## Description

Open channels stay loaded in the background, so changing between them is instant. Kibitz plays the stream, shows chat, rewinds, cuts clips and records. Before the disk is full, recording stops or the oldest recordings go.

Watching needs no account. Low latency without ads needs the login of your browser, because ads reach some streams that are not signed in. The [guide](docs/guide.html#latency) says what that means for your account.

The keys follow Vim or Twitch. Settings, keys, filters, layouts and themes are text files.

## Getting Started

### Dependencies

* Linux on x86-64 with Wayland, glibc 2.35 or newer and libva
* Or macOS 13 or newer on Apple silicon

### Installing

Download the file for your system from the [latest release](https://github.com/ramirc0/kibitz/releases/latest).

On Linux, unpack it and put `kibitz` into a folder on your `PATH`:

```sh
tar -xf kibitz-*-linux.tar.zst
install -Dm755 kibitz-*-linux/kibitz ~/.local/bin/kibitz
install -Dm644 kibitz-*-linux/kibitz.desktop ~/.local/share/applications/kibitz.desktop
```

On a Mac, unpack it and move `Kibitz.app` to the Applications folder. Apple has not checked the app, so macOS blocks it until you run this once:

```sh
xattr -dr com.apple.quarantine /Applications/Kibitz.app
```

After that, Kibitz [updates itself](docs/guide.html#updates).

To build it yourself, install Rust, FFmpeg 9 with its headers, libclang and pkg-config. Then run `cargo build --release`.

### Executing program

```sh
kibitz CHANNEL CHANNEL
```

Without a channel, it opens those of last time. On a Mac, the program is `/Applications/Kibitz.app/Contents/MacOS/kibitz`.

## Help

Press `?` in the app for all keys. `kibitz --help` lists the commands for a shell.

The [docs](https://ramirc0.github.io/kibitz/) cover the settings, the files and recording.

## Authors

Christian Ramirez

## Version History

See [CHANGELOG.md](CHANGELOG.md) or the [release history](https://github.com/ramirc0/kibitz/releases).

## License

This project is licensed under the MIT License. See [LICENSE](LICENSE).

## Acknowledgments

* [Other Place](https://github.com/serumtoxin/other-place), whose Twitch and player crates Kibitz uses
* [GPUI](https://gpui.rs)
* [Lucide](https://lucide.dev), for the icons
* [Twemoji](https://github.com/jdecked/twemoji), for the emoji
* [Tinted Theming](https://github.com/tinted-theming/schemes), for the color schemes
