<img src="assets/icon.png" width="96" alt="">

# Slipcurrent

A native music player for Windows and Mac, written in Rust with [GPUI](https://www.gpui.rs). Dark, quiet, and careful with your sound. No browser inside.

![Slipcurrent playing a song: Home, the full player with lyrics and the Sound page](docs/demo.webp)

[Watch it sharper and smoother](docs/demo.mp4)

![Home, with the library on the left and the queue on the right](docs/home.png)

| The full player, with synced lyrics | Equalizer and spatial audio |
| --- | --- |
| ![The full player](docs/player.png) | ![The Sound page](docs/sound.png) |

## Get it

Download the newest version from [Releases](https://github.com/WTJEE/slipcurrent/releases/latest).

- **Windows 10 or 11**: unpack the `.zip` and start `Slipcurrent.exe`. If Windows warns about an unknown publisher, choose **More info**, then **Run anyway**.
- **Mac with macOS 12 or newer**, Apple or Intel chip: open the `.dmg` and drag Slipcurrent into Applications. It isn't signed with a paid Apple account, so macOS refuses the first start. Open **System Settings → Privacy & Security**, scroll down and press **Open Anyway**.

## Where the music comes from

- **Internet Archive**: live concerts in FLAC, to stream or download.
- **Your files**: choose a folder in Settings, or drop one on the window.
- **Your server**: Navidrome, Gonic and other Subsonic-compatible servers.
- **Audius**: popular songs and search on an open platform for independent artists. Streams are 320 kbps MP3. You can download a song only if its artist allows it.
- **Spotify**: your playlists and liked songs, search for songs, artists and albums, and a page for every artist with their songs, albums and singles. Songs play inside Slipcurrent through [Soloist](https://developer.spotify.com/documentation/soloist), Spotify's own background player, so the Spotify app stays closed. Nothing is downloaded for offline use.

Audius only has MP3, so it's hidden until you turn it on in Settings.

### Connecting Spotify

You need Spotify Premium. On a Mac you also need an Apple chip and macOS 13 or newer, because Spotify makes no player for Intel Macs. Two things come from Spotify's site, once: a Client ID for your playlists and search, because Spotify limits a private app to its owner and five others, and a Soloist key for the sound, which Spotify asks everyone to make for themselves.

1. Open **Spotify** in Slipcurrent and press the button that opens the [Spotify dashboard](https://developer.spotify.com/dashboard). Create an app there, choose **Web API** and paste the redirect URI, which Slipcurrent has already copied for you (`http://127.0.0.1:8898/callback`).
2. Copy the **Client ID**, come back and press **Paste and connect**. The Client Secret is never needed.
3. Get your [Soloist key](https://developer.spotify.com/dashboard/soloist) and paste it on the same page. Slipcurrent then downloads Soloist (about 10 MB) straight from Spotify.
4. Once only: open any Spotify app on the same network and pick **Slipcurrent** from its list of devices.

Soloist sends sound to your sound card itself, with exclusive mode if you have it on. The equalizer and other effects apply only to music from other sources. The player bar shows the quality Spotify reports; lossless has to be included in your plan.

On the **Sound** page you choose the most Spotify may send (Lossless, Very high, High or Normal) and whether it levels the volume between songs.

To share a build with friends, set `SLIPCURRENT_SPOTIFY_ID` to your Client ID while building. They then only press **Connect Spotify**, after you have added them under User Management in the dashboard. A Client ID is public; never build in a Client Secret.

**Disconnect** removes the sign-in, the key and Soloist from your computer.

## Sound

- **Exclusive mode** (WASAPI on Windows, CoreAudio on a Mac) bypasses the system's mixer and sets your DAC to the song's own sample rate.
- **Bit-perfect output** when the device accepts the file's format, volume is at 100% and effects are off. The player bar tells you whether you're getting it, and the Sound page shows every step on the way out.
- **Gapless playback** between songs, or a crossfade of 3, 6 or 12 seconds. Albums always stay gapless.
- **Headphone correction**: load a parametric EQ file for your model from [AutoEq](https://autoeq.app).
- **Volume levelling** from ReplayGain tags. Files without tags are measured in the background (ITU-R BS.1770).
- **Fuller at low volume** brings back the bass and treble that ears lose when music is quiet.
- **Spatial audio** for headphones: Studio, Room or Hall puts two speakers in front of you instead of inside your head.
- **Ten-band equalizer** with presets and a curve you can pull into shape.
- **Deep bass** adds the harmonics that let small speakers and headphones suggest notes they can't reach.
- **Crossfeed, balance and resampling**. Everything is processed in 64-bit, with a look-ahead limiter against clipping and noise-shaped dither for 16-bit devices.
- **Quick tuning** with six sliders (bass, vocals, treble, width, loudness, deep bass) and ready mixes, for everything except Spotify, which doesn't allow it.

No player can improve on a lossless file. What it can do is leave it untouched, and play hi-res recordings at their full rate if you have them.

## Everyday things

Click the name of an artist or an album, wherever it stands, to open its page. Playlists, liked songs, a queue you can edit, shuffle and repeat, synced lyrics from `.lrc` files or tags, a sleep timer, media keys, and search that shows your own files as you type. Point at something and it starts loading, so it plays the moment you click. The side panels can be dragged wider or narrower.

Michelangelo's David, made of 110,000 points of light, sways on the Home page and trembles with the bass. Waves of the same points fill the player bar. In the full player a ring of light surrounds the cover, and strands of light wind around it towards the line being sung. They are blue, or take the colours of the cover if you choose so in Settings. They rest when the music does, and you can turn them off in Settings. On Windows, nothing is drawn while other windows cover the player or it is minimized. The music goes on.

On a Mac, use ⌘ instead of Ctrl.

| Key | Action |
| --- | --- |
| Space | Play or pause |
| ← → | Skip 5 seconds |
| Ctrl + ← → | Previous or next song |
| ↑ ↓, M | Volume, mute |
| S, R, L | Shuffle, repeat, like |
| Ctrl + F | Search |

## Build it

You need Rust (`rust-toolchain.toml` picks the version) and, on Windows, the Visual Studio Build Tools with the C++ workload. On a Mac the Xcode Command Line Tools are enough.

```powershell
cargo run --release
```

If the linker on Windows says a path is too long, set `CARGO_TARGET_DIR` to something short, such as `C:\t`.

Run the tests with `cargo test --release`. Add `-- --include-ignored` to include the ones that need a network connection and audio hardware.

`tools/mac/bundle.sh` turns a Mac build into an app and a disk image. GitHub Actions tests and builds every push for both systems. When a push to `main` raises the version in `Cargo.toml`, it also publishes a release.

## Credits

- The head is made from a [3D scan of a cast of Michelangelo's David](https://commons.wikimedia.org/wiki/File:Michelangelo_Buonarroti,_Hoved_fra_statuen_af_David,_,_KAS2232,_Statens_Museum_for_Kunst,_3D_model.stl) (KAS2232) by Statens Museum for Kunst, Copenhagen, in the public domain. `tools/head` holds the scripts that turn it into points.
- `vendor` holds the part of GPUI that shows windows on Windows, with a small change, so that it rests while nothing moves ([Apache-2.0](vendor/gpui_platform_windows/LICENSE-APACHE)).
- Text input in `src/ui/input.rs` is based on GPUI's `input` example, by Zed Industries ([Apache-2.0](licenses/GPUI-LICENSE-APACHE.txt)).
- The interface uses [Inter](https://github.com/rsms/inter), cut to static weights ([SIL Open Font License](assets/fonts/Inter-LICENSE.txt)).
- The albums in the screenshots are made up.
