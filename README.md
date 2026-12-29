# HatoPlayarr

A desktop music player for [Navidrome](https://www.navidrome.org) that can also get the
albums you're missing via [Lidarr](https://lidarr.audio).

![An artist page with three songs selected and their right-click menu open, an album downloading in the play queue, and synced lyrics below it](docs/screenshot.png)

https://github.com/user-attachments/assets/890b8a22-da99-47fa-bd94-214f641cdd3b

*Hato* (鳩) is Japanese for pigeon, and *Playarr* is a nod to the \*arr apps.

## Features

- **Your library:** albums, artists, songs, genres and playlists from Navidrome, and a page with
  all your favorites. Gapless playback, optional crossfade and even volume, a choice of sound
  device, and scrobbling.
- **Playlists:** drag songs, albums or artists onto a playlist in the sidebar to add them, with an
  Undo. Create, rename and reorder your own playlists.
- **Drag into the queue:** drop the same things between any two songs in the queue.
- **Several songs at once:** Ctrl+click songs in a list or the queue to select them, or Shift+click
  to select all up to there. Then right-click to play, queue or remove them together, or drag them.
- **Queue albums you don't have yet:** artist pages and search also show what's missing from
  your library. Play or queue a missing album and Lidarr starts looking for it. It waits in
  the queue, showing its progress, until its songs arrive.
- **Lidarr's artist settings:** an artist's page shows whether Lidarr monitors them. Change that,
  which new albums it gets and which profiles it uses, or search for all wanted albums, without
  opening Lidarr.
- **Wanted:** every album Lidarr is still looking for on one page, and the wanted ones that aren't
  out yet with their release dates. Search for one or all of them, choose a release yourself, or
  stop wanting one.
- **Auto DJ:** adds fitting songs when the queue is about to run out. It only picks from your
  library and never downloads anything.
- **Radio:** right-click a song or artist and choose "Start radio" to play about 50 songs that go
  well with it, from your library.
- **Suggestions:** artists similar to the one playing that you don't have, ready to add to
  Lidarr.
- **Downloads:** the Activity page follows Lidarr's queue, warns about failed downloads and
  stuck imports, and can remove a download or search for another release.
- **Lyrics:** synced lyrics from your server or [LRCLIB](https://lrclib.net). Click a line to
  jump to it.
- **Full-screen view:** click the cover in the player bar for the song's cover, details and lyrics,
  large. Escape closes it.
- **Sleep timer:** the moon in the player bar stops the music after 15 minutes to 2 hours, or after
  the current song.
- **Side bar your way:** the queue, lyrics and suggestions sit on top of each other. Drag a
  title bar to reorder them, click it to fold one, and drag the line between two to resize them.
  Drag the side bar's left edge to make it wider or narrower.
- **Discord:** optionally shows what you're playing on your Discord profile, with the cover and
  a time bar.
- **Desktop integration:** media keys, `playerctl` and desktop widgets work through MPRIS.
  On Windows, media keys use the system's own media controls. The queue is still there after
  a restart.

## Requirements

- Linux with mpv 0.38 or newer (the AppImage brings its own); it's developed on NixOS with sway.
  There's also an **experimental** version for 64-bit Windows 10 and newer.
- A Navidrome server. Other OpenSubsonic servers mostly work too.
- Lidarr, only if you want to find and download missing music.

Music tagged with MusicBrainz IDs (for example by [Picard](https://picard.musicbrainz.org))
gives the best results, because those IDs tie your library, Lidarr and ListenBrainz together.

## Download

The [releases page](https://github.com/FriendlyPigeon/HatoPlayarr/releases) has files that need no
installing:

- **Windows:** unpack the zip anywhere and start `hatoplayarr.exe`. It isn't signed, so Windows may
  ask for confirmation the first time.
- **Linux:** make the AppImage executable (`chmod +x hatoplayarr-*.AppImage`) and start it. It
  needs a system as new as Debian 13 or Ubuntu 26.04; it doesn't start on Ubuntu 24.04 or Linux
  Mint 22.

On NixOS, use the package below instead.

## Install on NixOS

With flakes, this installs the app with its launcher entry:

```sh
nix profile add github:FriendlyPigeon/HatoPlayarr
```

Or add it to your system's `flake.nix`, so it updates with the rest:

```nix
inputs.hatoplayarr = {
  url = "github:FriendlyPigeon/HatoPlayarr";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

The package is `hatoplayarr.packages.x86_64-linux.default`, for `environment.systemPackages` or
Home Manager's `home.packages`. Without flakes, `package.nix` works with `callPackage`.

## Build and run

You need Rust 1.90 or newer. On NixOS, or anywhere with Nix, `shell.nix` provides the rest:

```sh
nix-shell
cargo run --release -p app
```

With direnv, `direnv allow` replaces the first step. The finished program is
`target/release/hatoplayarr`; on NixOS, start it from the same shell so it finds its libraries.

Without Nix, install a C compiler, CMake, pkg-config, and the development files for libmpv
(from mpv 0.38 or newer) and D-Bus, then run the same `cargo` command. On Debian 13,
`scripts/package-appimage.sh` makes the AppImage; the workflow in `.github/workflows` lists the
packages it needs.

### For Windows

The Windows version is built on Linux too, with Nix and [rustup](https://rustup.rs):

```sh
rustup target add x86_64-pc-windows-gnu
nix-shell windows.nix --run scripts/package-windows.sh
```

This makes the same zip as on the releases page, in `target`.

### Releasing

GitHub tests every push, and builds both downloads for every push to `main`. For a release, raise
`version` in `Cargo.toml`, then push a tag with the same number, such as `v0.2.0`. GitHub makes a
draft release with the files, which stays private until you publish it.

## Setting up

Everything is under **Settings** in the app:

1. **Library server:** your Navidrome address, username and password.
2. **Lidarr** (optional): its address and API key, found in Lidarr under Settings → General →
   Security. You can then choose the root folder and profiles for new music.

Auto DJ is off until you turn it on, in Settings or with the button in the player bar.

| File | What's in it |
|---|---|
| `~/.config/hatoplayarr/settings.toml` | Settings, without passwords, so it's safe in dotfiles |
| `~/.config/hatoplayarr/secrets.toml` | Navidrome password and Lidarr API key |
| `~/.local/share/hatoplayarr/queue.json` | The play queue and position |
| `~/.cache/hatoplayarr/covers` | Cover images |

On Windows these are in `%APPDATA%\hatoplayarr`, with covers in `%LOCALAPPDATA%\hatoplayarr`.

`secrets.toml` can only be read by your user, but it is **not encrypted**. On Windows, that
protection comes from your user folder's permissions.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Space | Play or pause |
| Ctrl+← / Ctrl+→ | Previous or next song |
| Ctrl+↑ / Ctrl+↓ | Volume up or down |
| M | Mute |
| F | Full-screen view of what's playing |
| F11 | Make the window fill the screen |
| Alt+← / Alt+→ | Back or forward a page |
| Ctrl+K or `/` | Search |
| Ctrl+A | Select every song on the page, or in the queue with the pointer over it |
| Escape | Close a menu, dialog, enlarged cover or the full-screen view, cancel a drag, or clear the selection |

## What gets sent where

Besides your own Navidrome and Lidarr servers, the app contacts:

| Service | What it's for | What it's sent | Turn it off |
|---|---|---|---|
| [ListenBrainz](https://listenbrainz.org) | Similar artists, genres, links, discographies | MusicBrainz IDs of artists and albums | Settings → Discovery |
| [LRCLIB](https://lrclib.net) | Lyrics your server doesn't have, while the Lyrics panel is open | Title, artist, album and length | Settings → Lyrics |
| Discord, through its app on your computer | Showing what you're playing on your profile | Title, artist, album, the cover's public address and the position in the song | Off until you turn it on in Settings → Discord |
| [MusicBrainz](https://musicbrainz.org) | A public cover for Discord, for albums the Cover Art Archive doesn't know by ID | Album title and artist | Same as Discord |
| [Cover Art Archive](https://coverartarchive.org) | A public cover for Discord | MusicBrainz IDs of albums | Same as Discord |
| Image hosts such as the [Cover Art Archive](https://coverartarchive.org) | Covers for music you don't have, and some artist photos | The image's address | – |

Your server's address never goes to Discord. Only Discord needs an account. Scrobbles go only to
your Navidrome server, which may pass them on if you've set that up there.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --check
```

The tests need no servers and make no sound. To run them as Windows programs, in Wine:

```sh
nix-shell windows.nix --run "cargo test --workspace"
```

Every outside service sits behind a trait in `music-core`, so it can be swapped without
touching the player: a Jellyfin library or a Soulseek downloader would each be one new crate.
Only `app` knows which services are in use.

| Crate | What it does |
|---|---|
| `music-core` | The shared types and the traits each service implements |
| `library-subsonic` | Library: Navidrome and OpenSubsonic |
| `acquire-lidarr` | Getting music: Lidarr |
| `similar-listenbrainz` | Similar artists and artist details: ListenBrainz |
| `lyrics-lrclib` | Lyrics: LRCLIB |
| `presence-discord` | Showing what's playing: Discord |
| `audio-engine` | Playback through libmpv |
| `player` | The queue, playback control, scrobbling and Auto DJ |
| `discovery` | Works out what's missing from the library and when it arrives |
| `app` | The interface, built with [iced](https://iced.rs) |

These environment variables help with testing:

| Variable | Meaning |
|---|---|
| `HATOPLAYARR_AO` | mpv audio output; `null` plays silently |
| `HATOPLAYARR_LISTENBRAINZ_URL` | Another similar-artists endpoint |
| `HATOPLAYARR_LISTENBRAINZ_API_URL` | Another ListenBrainz API root |
| `HATOPLAYARR_LRCLIB_URL` | Another LRCLIB API root |
| `HATOPLAYARR_DISCORD_SOCKET` | Another socket (named pipe on Windows) to look for Discord at |
| `HATOPLAYARR_MUSICBRAINZ_URL` | Another MusicBrainz API root |
| `HATOPLAYARR_COVER_ART_URL` | Another Cover Art Archive |
| `RUST_LOG` | Log filter, for example `info,hatoplayarr=debug` |

## Credits and license

The Lidarr support, similar artists and much of how the player behaves come from a fork of
[Feishin](https://github.com/jeffvli/feishin). Icons are Google's Material Design icons
(Apache 2.0). HatoPlayarr isn't affiliated with Navidrome, Lidarr or Discord.

Licensed under the [GNU General Public License v3.0](LICENSE).
