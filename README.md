# Slipcurrent

A native music player for Windows, written in Rust with [GPUI](https://www.gpui.rs). Dark, quiet, and careful with your sound. No browser inside.

![An album page with the queue on the right](docs/album.png)
![The full player with synced lyrics](docs/player.png)

## Where the music comes from

- **Audius**: popular songs and search on an open platform for independent artists. Streams are 320 kbps MP3. You can download a song only if its artist allows it.
- **Internet Archive**: live concerts in FLAC, to stream or download.
- **Your files**: choose a folder in Settings, or drop one on the window.
- **Your server**: Navidrome, Gonic and other Subsonic-compatible servers.

- **Spotify**, in its own section: your playlists, liked songs and search, through the official Web API. Songs play in your Spotify app, which Slipcurrent controls, so they don't go through the lossless output described below. Nothing is downloaded.

### Connecting Spotify

Spotify gives each app access for only a few people, so everyone brings their own Client ID. You need Spotify Premium.

1. Create an app in the [Spotify dashboard](https://developer.spotify.com/dashboard) and choose **Web API**.
2. Add the redirect URI `http://127.0.0.1:8898/callback`.
3. Open **Spotify** in Slipcurrent, paste the **Client ID** and sign in. The Client Secret is never needed.

Your sign-in is kept in Windows Credential Manager. **Disconnect** removes it.

## Sound

- **WASAPI exclusive mode** bypasses the Windows mixer and sets your DAC to the song's own sample rate.
- **Bit-perfect output** when the device accepts the file's format, volume is at 100% and effects are off. The player bar tells you whether you're getting it, and the Sound page shows every step on the way out.
- **Gapless playback** between songs.
- **Equalizer, headphone crossfeed, ReplayGain and resampling**, all processed in 64-bit.

No player can improve on a lossless file. What it can do is leave it untouched, and play hi-res recordings at their full rate if you have them.

## Everyday things

Playlists, liked songs, a queue you can edit, shuffle and repeat, synced lyrics from `.lrc` files or tags, a sleep timer, media keys, and search that shows your own files as you type.

| Key | Action |
| --- | --- |
| Space | Play or pause |
| ← → | Skip 5 seconds |
| Ctrl + ← → | Previous or next song |
| ↑ ↓, M | Volume, mute |
| S, R, L | Shuffle, repeat, like |
| Ctrl + F | Search |

## Build it

You need Rust (`rust-toolchain.toml` picks the version) and the Visual Studio Build Tools with the C++ workload.

```powershell
cargo run --release
```

If the linker says a path is too long, set `CARGO_TARGET_DIR` to something short, such as `C:\t`.

Run the tests with `cargo test --release`. Add `-- --include-ignored` to include the ones that need a network connection and audio hardware.

## Credits

- Text input in `src/ui/input.rs` is based on GPUI's `input` example, by Zed Industries ([Apache-2.0](licenses/GPUI-LICENSE-APACHE.txt)).
- The interface uses [Inter](https://github.com/rsms/inter), cut to static weights ([SIL Open Font License](assets/fonts/Inter-LICENSE.txt)).
- The albums in the screenshots are made up.
