# Slipcurrent

A native music player for Windows, written in Rust with [GPUI](https://www.gpui.rs). Dark, quiet, and careful with your sound. No browser inside.

![An album page with the queue on the right](docs/album.png)
![The full player with synced lyrics](docs/player.png)

## Where the music comes from

- **Internet Archive**: live concerts in FLAC, to stream or download.
- **Your files**: choose a folder in Settings, or drop one on the window.
- **Your server**: Navidrome, Gonic and other Subsonic-compatible servers.
- **Audius**: popular songs and search on an open platform for independent artists. Streams are 320 kbps MP3. You can download a song only if its artist allows it.
- **Spotify**: your playlists, liked songs and search. Songs play inside Slipcurrent through [Soloist](https://developer.spotify.com/documentation/soloist), Spotify's own background player, so the Spotify app stays closed. Nothing is downloaded for offline use.

Audius only has MP3, so it's hidden until you turn it on in Settings.

### Connecting Spotify

You need Spotify Premium. Spotify gives each app access for only a few people, so everyone brings their own Client ID.

1. Create an app in the [Spotify dashboard](https://developer.spotify.com/dashboard), choose **Web API** and add the redirect URI `http://127.0.0.1:8898/callback`.
2. Open **Spotify** in Slipcurrent, paste the **Client ID** and sign in. The Client Secret is never needed.
3. Get your [Soloist key](https://developer.spotify.com/dashboard/soloist) and paste it on the same page. Slipcurrent then downloads Soloist (about 10 MB) straight from Spotify.
4. Once only: open any Spotify app on the same network and pick **Slipcurrent** from its list of devices.

Soloist sends sound to your sound card itself, with exclusive mode if you have it on. The equalizer and other effects apply only to music from other sources. The player bar shows the quality Spotify reports; lossless has to be included in your plan.

**Disconnect** removes the sign-in, the key and Soloist from your computer.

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
