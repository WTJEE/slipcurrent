# Slipcurrent

Natywny odtwarzacz muzyki na Windows, napisany w Ruście i GPUI. Bez przeglądarki w środku.

![Album](docs/album.png)
![Odtwarzacz](docs/player.png)

## Skąd jest muzyka

- **Audius**: popularne utwory i szukanie. To otwarta platforma niezależnych artystów. Strumień to MP3 320, a pobrać można tylko to, na co pozwolił artysta.
- **Internet Archive**: koncerty we FLAC, do słuchania i pobierania.
- **Twoje pliki**: wskaż folder albo upuść go na okno.
- **Twój serwer**: Navidrome, Gonic i inne zgodne z Subsonic.

Nie ma tu katalogu Spotify. Pobieranie z niego wymagałoby łamania zabezpieczeń DRM.

## Dźwięk

- WASAPI exclusive: omija mikser Windows i ustawia częstotliwość przetwornika pod utwór.
- Bit-perfect, gdy urządzenie przyjmuje format pliku, głośność jest na 100% i efekty są wyłączone. Aplikacja pokazuje przy utworze, czy tak jest.
- Przejścia między utworami bez przerwy.
- Korektor, crossfeed, ReplayGain i zmiana częstotliwości liczone na 64 bitach.

Bezstratnego pliku nie da się „ulepszyć”. Najlepsze, co może zrobić odtwarzacz, to niczego po drodze nie zepsuć i zagrać hi-res, jeśli masz takie nagranie.

## Budowanie

Potrzebny jest Rust (wersję wybiera `rust-toolchain.toml`) i Visual Studio Build Tools.

```powershell
cargo run --release
```

Jeśli linker zgłosi zbyt długą ścieżkę, ustaw krótki `CARGO_TARGET_DIR`, na przykład `C:\t`.

Testy: `cargo test --release`. Test z prawdziwą siecią: dodaj `-- --include-ignored`.

## Podziękowania

Obsługa pola tekstowego w `src/ui/input.rs` opiera się na przykładzie `input` z GPUI (Apache-2.0, Zed Industries).
