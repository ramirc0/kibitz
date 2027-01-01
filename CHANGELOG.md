# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2027-01-01

### Added

- Kibitz updates itself. Once a day it asks GitHub whether a newer version is out, and a card offers to install it. The download gives way to video, and the new version starts when you say so. With "Install automatically" in the settings, the card comes when the new version is ready.
- The new page "Updates" in the settings turns the daily question off, asks at once, or follows every change instead of only releases. The command `update` does what is next. The request to GitHub holds nothing about you.
- A copy from a package manager only says that a newer version is out, and links to what is new.
- Kibitz notices when another version was installed while it runs, such as by a package manager. A card offers a restart. If only its icon in the tray is left, the next window opens in the new version.
- The command `restart` starts Kibitz again with the same channels and the same sound. While something records, it says so and does nothing.
- `kibitz --volume 30` starts with that volume, and `kibitz --version` prints the version.
- `P` starts a message with what the clipboard has, or `Ctrl-v` with the Twitch keys. With `yy` before it, you write a message of somebody else again.
- A click on a message shows a button at its end that copies it.
- The line for messages shows how long a message is once it has more than the 500 characters that Twitch takes. `Enter` then keeps it there, so you can shorten it.

### Changed

- A copied message is only what was written, so you can paste it into chat. The name of its author came along. Several messages keep their names.
- While something records, the icon of the recordings in the status line is red. Small windows showed no sign of a recording.

### Fixed

- "Launch at login" and `kibitz record` start the newest version after an update. With Nix, they went on with the old one until its files were deleted.
- "Dropped frames" no longer counts pictures that were due while the window was out of sight, such as on another workspace. Each return added about 50. The log no longer calls a short absence a jump.
- If 7TV, BetterTTV or FrankerFaceZ does not answer when a channel opens, Kibitz asks again until it does. Its emotes stayed plain words until the next start.
- When Kibitz starts, a mistake in `settings.kdl` costs only its own line. Until now, every other choice in the file was lost until you fixed it.
- "Advanced" in the settings stays in sight in low windows. Only the names of the pages scroll.
- The search and "Advanced" show in the settings of narrow windows too. What you typed there after `/` worked as keys, so it could change options.
- "Overlay chat opacity" changes the chat over the picture alone. It changed the controls, the statistics and the cards in the corner too, so at 0 % they had no ground.
- A very long text no longer stops the picture when you paste it. A line takes up to 2000 characters, and Kibitz says when a text is too long.
- The line for text shows the end of a long draft, where the cursor is. It showed the start.
- Words below a card in the corner no longer shine through it, such as the name of a channel that is offline.
- In a small window, "Close tab" and the other choices after a stream fit, and the mouse reaches them. They were cut off, and the controls lay over them as soon as it moved.
- In a low window, the card of a chatter keeps its keys in sight. Its list of messages gets shorter instead.
- The card of a new recording and the statistics fit over a small picture. Their lower end was cut off.
- In fullscreen, the cards and the statistics lie above the chat. In small windows, it covered them.
- Notes over the picture such as "Ad break", mentions in other channels and the statistics stand one below another. They covered each other.
- A long name breaks onto the next line in a narrow chat. It ran over the edge.
- In small windows, the status line has room for what Kibitz says, such as "1 message copied", and for the keys you have typed. A long name left none.
- The cards beside a second picture show only what fits. In small windows, the time of the stream was cut off, and two cards stood in the space for one.
- On Linux, a playback that is already over no longer asks for a higher priority. Each change of the channel left a refused request in the log.

## [0.1.4] - 2026-12-31

### Changed

- A channel that you watch and record at the same time is downloaded once instead of twice.
- Pictures and sound go before other programs, so fewer pictures come late while the computer is busy. On Linux, this needs RealtimeKit, which PipeWire uses too.

## [0.1.3] - 2026-12-31

### Added

- `Up` and `Down` in the line for messages go through what you sent, like in Vim. They keep to messages that begin with what you typed. `Ctrl-p` and `Ctrl-n` go through all of them.

### Changed

- When every copy of a stream has the ad, a cover with the time replaces the picture that stood still. The stream comes back by itself.
- Low latency and blocked ads can be on together. Most ad breaks do not reach the stream. An ad that does reach it shows, because nothing else comes in time. With a website token, Kibitz gets around those too. The guide says what it does with that login, and why only a login works.
- Low latency stays 5 seconds behind the newest video instead of 4, so a slow download stops the picture less often.

### Fixed

- A segment that stops coming goes on over another connection after 1 second. Before, everything after it waited too, and the picture once stood still for 22 seconds.
- Without a website token, low latency goes on in another session after 2 seconds without anything new. It waited for 12, and the picture stood still.
- Ads that play stay out of the rewind buffer, so they take no space on the disk. Recordings had none before either.
- Long names, titles and categories end with dots and leave room for what stands next to them. They ran over the edge in the list of emotes, the status line, the channel list and the list of recordings.
- The help, the settings, the search for channels, the card of a viewer and the list of recordings fit into narrow windows. Parts of them were cut off.
- The labels of `F` go away when the window changes its size. They stayed in the old places.
- `Enter` takes the picked emote or name while their list shows, like in Chatterino. It sent the message with `:` and the letters so far.

## [0.1.2] - 2026-12-31

### Added

- The log says when the picture stops, jumps or gets small, when a stream ends, when sound is missing, and what each minute added up to.

### Changed

- The picture stays 16 seconds behind the newest video instead of 12. The small picture steps in less often during ad breaks.
- Low latency works together with blocked ads if a website token is there. When ads reach the stream, Kibitz opens about 15 to 30 short sessions with your Twitch login. The settings and the guide say why. Without the token, the picture stays 16 seconds behind.
- The buffer is at least 16 seconds. With less, the picture could stop in ad breaks.
- Streams open without the website token, unless the token gets a better picture or no ads. Most ad breaks do not reach a stream that opens like that.
- In fullscreen, the status line shows only for a search, half a key command, a note or a problem.

### Fixed

- The picture and the sound no longer skip up to a second after an ad break or a pause of the stream.
- The status line no longer covers the line for messages of a chat that was moved in fullscreen.
- A chat that was moved in fullscreen no longer covers the controls.
- Your own messages show in chat at once. They waited until the picture had caught up.
- Wide emotes no longer cover the names in the list of emotes while writing.
- The picture no longer stops at the end of an ad break when the stream does not follow yet.
- A server error of Twitch no longer ends the stream for half a minute. The picture goes on while Kibitz opens the stream again.
- A stream that ends during an ad break counts as over. The last picture stayed for good.
- The picture no longer stays still for good when Twitch sends one viewer nothing more. Kibitz opens the stream again after 12 seconds.
- The small picture no longer steps in every few minutes, for hours after some ad breaks. Kibitz kept to the recording of Twitch, which comes later than the stream.
- The end of an ad no longer shows after some breaks, and the picture no longer stops for two seconds after it. Twitch sent it as if it were the stream.
- The picture no longer gets small or stops for two seconds after some ad breaks, because of wrong dates from Twitch.
- The picture no longer stops where Twitch leaves out a few seconds outside of ad breaks. They come from the recording that Twitch makes.
- The picture no longer stops when Twitch sends one viewer nothing for half a minute.
- The picture no longer stops when Twitch sends one viewer only video that is old already.
- Full quality no longer goes away for a few seconds when Twitch leaves a request unanswered. It asks again after one second instead of six.
- Full quality no longer waits for the end of some ad breaks because an earlier one had ended late.
- The sound goes on in full quality where the small stream has none.
- The picture no longer jumps ahead because it is a few seconds late.
- With ads allowed, the picture no longer stops while the same ad comes several times in a row.
- With ads allowed, low latency no longer jumps ahead when an ad begins and stops when it ends.
- The sound no longer skips for a moment every few minutes when the clock of the speakers runs a little differently.
- The picture of streams with 59.94 or 29.97 frames per second no longer gets closer to the end of the stream, by 3.6 seconds in an hour. After an hour, it could stop in ad breaks, and later at any time.
- Sound no longer has holes and comes ever later when the speakers have a higher sample rate than the stream, such as 48 kHz and 44.1 kHz.
- The sound no longer skips for a moment about once an hour.
- The sound of streams with 59.94 or 29.97 frames per second no longer skips for a moment every two minutes.

## [0.1.0] - 2026-12-29

### Added

- Twitch channels that stay loaded in the background, so changing between them is instant.
- Keys as in Vim or as on Twitch, with key hints, labels to click by typing, and commands after `:`.
- Chat with emotes and badges of Twitch, 7TV, BetterTTV and FrankerFaceZ. Badges of Chatterino show too.
- Signing in to Twitch with a code, to write messages and see which followed channels are live.
- Filters that highlight or hide messages, notes about chatters, and a page with all mentions.
- Ad breaks without ads, which can be switched off.
- Rewinding a live stream, clips, a second picture and low latency.
- Recording with chat, also without a window. It stops or deletes the oldest recordings before the disk is full.
- A page with all recordings, search in their chat, and export to MP4.
- Notifications for mentions and for channels that go live or change category.
- Settings, keys, filters, layouts and themes as text files that count as soon as they are saved.
- Color schemes of the Tinted Theming collection.
- The commands `record`, `recordings`, `status` and `run` for a shell.
- Builds for Linux on x86-64 and for macOS on Apple silicon.

[Unreleased]: https://github.com/ramirc0/kibitz/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/ramirc0/kibitz/compare/v0.1.4...v0.2.0
[0.1.4]: https://github.com/ramirc0/kibitz/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/ramirc0/kibitz/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/ramirc0/kibitz/compare/v0.1.0...v0.1.2
[0.1.0]: https://github.com/ramirc0/kibitz/releases/tag/v0.1.0
