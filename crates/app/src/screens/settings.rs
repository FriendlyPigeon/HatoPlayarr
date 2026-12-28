//! Settings: server connection, playback and Auto DJ.

use std::fmt;

use audio_engine::AudioDevice;
use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, slider, text, text_input, toggler,
};
use iced::{Alignment, Element, Fill};
use music_core::{AcquisitionOptions, NamedOption, PresenceStatus};
use player::{AutoDjMode, AutoDjStrategy, LevelStore};

use crate::app::Message;
use crate::format;
use crate::router::PageId;
use crate::settings::{PlaybackSettings, Settings};
use crate::theme;
use crate::widgets::{self, page_scroll};

/// The server fields being edited; only applied once the connection test passes.
#[derive(Debug, Clone, Default)]
pub struct Form {
    pub url: String,
    pub username: String,
    pub password: String,
    pub status: Status,
    pub lidarr_url: String,
    pub lidarr_key: String,
    pub lidarr_status: Status,
    /// The connected sound devices, once they were looked up.
    pub devices: Option<Vec<AudioDevice>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Connecting,
    Connected(String),
    Failed(String),
}

impl Form {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            url: settings.navidrome.url.clone(),
            username: settings.navidrome.username.clone(),
            password: settings.navidrome.password.clone(),
            status: Status::Idle,
            lidarr_url: settings.lidarr.url.clone(),
            lidarr_key: settings.lidarr.api_key.clone(),
            lidarr_status: Status::Idle,
            devices: None,
        }
    }

    fn can_connect(&self) -> bool {
        self.status != Status::Connecting
            && !self.url.trim().is_empty()
            && !self.username.trim().is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum FormMessage {
    Url(String),
    Username(String),
    Password(String),
    Connect,
    EvenVolume(bool),
    /// Start or stop measuring the whole library.
    MeasureLibrary(bool),
    Crossfade(bool),
    CrossfadeSeconds(u32),
    CrossfadeCommit,
    CrossfadeAlbums(bool),
    Output(Output),
    OutputChanged(Result<(), String>),
    /// Look up which sound devices are connected.
    FindDevices,
    DevicesFound(Result<Vec<AudioDevice>, String>),
    Bitrate(Bitrate),
    Scrobble(bool),
    AutoDj(bool),
    AutoDjStrategy(AutoDjStrategy),
    AutoDjMode(AutoDjMode),
    AutoDjCount(usize),
    AutoDjOnlySimilar(bool),
    LidarrUrl(String),
    LidarrKey(String),
    LidarrConnect,
    LidarrRootFolder(String),
    LidarrQuality(Choice),
    LidarrMetadata(Choice),
    LidarrSearchNow(bool),
    ListenBrainz(bool),
    LrcLib(bool),
    Discord(bool),
}

/// A Lidarr profile in a pick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice(pub NamedOption);

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.name)
    }
}

/// A sound device to play through.
#[derive(Debug, Clone)]
pub struct Output {
    /// `None` is the system's default.
    pub name: Option<String>,
    pub label: String,
    connected: bool,
}

impl PartialEq for Output {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.label.chars().count() > OUTPUT_CHARS {
            let start: String = self.label.chars().take(OUTPUT_CHARS - 1).collect();
            write!(f, "{}…", start.trim_end())?;
        } else {
            f.write_str(&self.label)?;
        }
        if !self.connected {
            f.write_str(" (not connected)")?;
        }
        Ok(())
    }
}

/// The devices to choose from, and which of them is chosen. That one is there even while it's
/// not connected.
fn outputs(playback: &PlaybackSettings, devices: Option<&[AudioDevice]>) -> (Vec<Output>, Output) {
    let default = Output {
        name: None,
        label: "System default".into(),
        connected: true,
    };
    let found = devices.unwrap_or_default();
    let same_label = |device: &AudioDevice| {
        let same = found.iter().filter(|d| d.description == device.description);
        same.count() > 1
    };
    let mut outputs = vec![default.clone()];
    outputs.extend(found.iter().map(|device| Output {
        name: Some(device.name.clone()),
        label: if device.description.is_empty() || same_label(device) {
            format!("{} ({})", device.description, device.name)
                .trim_start()
                .to_owned()
        } else {
            device.description.clone()
        },
        connected: true,
    }));
    let Some(name) = &playback.audio_device else {
        return (outputs, default);
    };
    let known = outputs.iter().find(|o| o.name.as_ref() == Some(name));
    let chosen = known.cloned().unwrap_or_else(|| {
        let missing = Output {
            name: Some(name.clone()),
            label: if playback.audio_device_label.is_empty() {
                name.clone()
            } else {
                playback.audio_device_label.clone()
            },
            // Until they were looked up, nobody knows.
            connected: devices.is_none(),
        };
        outputs.push(missing.clone());
        missing
    });
    (outputs, chosen)
}

/// Streaming quality: `None` streams the original file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitrate(pub Option<u32>);

impl fmt::Display for Bitrate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => f.write_str("Original"),
            Some(kbps) => write!(f, "{kbps} kbps"),
        }
    }
}

/// How much of a sound device's name fits on a line.
const OUTPUT_CHARS: usize = 78;

const BITRATES: [Bitrate; 5] = [
    Bitrate(None),
    Bitrate(Some(320)),
    Bitrate(Some(256)),
    Bitrate(Some(192)),
    Bitrate(Some(128)),
];

pub fn view<'a>(
    page: PageId,
    form: &'a Form,
    settings: &'a Settings,
    // `None` until connected.
    levels: Option<&LevelStore>,
    lidarr: Option<&'a AcquisitionOptions>,
    // `None` while showing it is turned off.
    presence: Option<PresenceStatus>,
) -> Element<'a, Message> {
    let msg = |m: FormMessage| Message::Settings(m);

    let status: Element<'a, Message> = match &form.status {
        Status::Idle => Space::new().into(),
        Status::Connecting => text("Connecting…").color(theme::MUTED).into(),
        Status::Connected(server) => text(format!("Connected to {server}"))
            .color(theme::SUCCESS)
            .into(),
        Status::Failed(error) => text(error).color(theme::DANGER).into(),
    };
    let connect = form.can_connect().then_some(msg(FormMessage::Connect));
    let server = card(
        "Library server",
        "Navidrome, or another OpenSubsonic server.",
        column![
            field(
                "Address",
                text_input("https://music.example.com", &form.url)
                    .on_input(|v| Message::Settings(FormMessage::Url(v)))
                    .on_submit_maybe(connect.clone())
                    .style(theme::input)
                    .padding(10)
                    .into()
            ),
            field(
                "Username",
                text_input("", &form.username)
                    .on_input(|v| Message::Settings(FormMessage::Username(v)))
                    .on_submit_maybe(connect.clone())
                    .style(theme::input)
                    .padding(10)
                    .into()
            ),
            field(
                "Password",
                text_input("", &form.password)
                    .secure(true)
                    .on_input(|v| Message::Settings(FormMessage::Password(v)))
                    .on_submit_maybe(connect.clone())
                    .style(theme::input)
                    .padding(10)
                    .into()
            ),
            row![
                button(text("Connect"))
                    .padding([8, 20])
                    .style(theme::pill)
                    .on_press_maybe(connect),
                status
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    );

    let playback = &settings.playback;
    let (outputs, output) = outputs(playback, form.devices.as_deref());
    let disconnected = (!output.connected)
        .then(|| note("It isn't connected right now, so songs play through the system's default."));
    let output = column![
        text("Play through"),
        // On its own line, as the names can be long.
        pick_list(outputs, Some(output), |v| {
            Message::Settings(FormMessage::Output(v))
        })
        .on_open(msg(FormMessage::FindDevices))
        .text_size(14)
        .width(Fill),
        disconnected,
    ]
    .spacing(6);
    let even_volume = column![
        setting(
            "Even out volume",
            toggler(playback.even_volume)
                .on_toggle(|v| Message::Settings(FormMessage::EvenVolume(v)))
                .into()
        ),
        note("Plays every song at a similar volume. Your music files aren't changed."),
    ]
    .spacing(4);
    let measuring = levels.filter(|_| playback.even_volume).map(measure_library);
    let crossfade_length = playback.crossfade.then(|| {
        setting(
            "Crossfade length",
            row![
                slider(
                    PlaybackSettings::CROSSFADE_SECONDS,
                    playback.crossfade_seconds,
                    |v| Message::Settings(FormMessage::CrossfadeSeconds(v))
                )
                .on_release(Message::Settings(FormMessage::CrossfadeCommit))
                .width(180)
                .style(theme::seek_slider),
                text(format!("{} s", playback.crossfade_seconds))
                    .width(36)
                    .align_x(Alignment::End)
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
        )
    });
    let crossfade_albums = playback.crossfade.then(|| {
        checkbox(playback.crossfade_albums)
            .label("Also crossfade from song to song within an album")
            .on_toggle(|v| Message::Settings(FormMessage::CrossfadeAlbums(v)))
    });
    let playback_card = card(
        "Playback",
        "",
        column![
            output,
            even_volume,
            measuring,
            setting(
                "Crossfade between songs",
                toggler(playback.crossfade)
                    .on_toggle(|v| Message::Settings(FormMessage::Crossfade(v)))
                    .into()
            ),
            crossfade_length,
            crossfade_albums,
            setting(
                "Streaming quality",
                pick_list(BITRATES, Some(Bitrate(playback.max_bitrate_kbps)), |v| {
                    Message::Settings(FormMessage::Bitrate(v))
                })
                .into()
            ),
            setting(
                "Report plays to the server (scrobbling)",
                toggler(playback.scrobble)
                    .on_toggle(|v| Message::Settings(FormMessage::Scrobble(v)))
                    .into()
            ),
        ]
        .spacing(12),
    );

    let dj = &settings.auto_dj;
    let auto_dj = card(
        "Auto DJ",
        "Keeps the music going: when the queue is about to run out, adds songs from your \
         library that fit what's playing. It only picks from your library; nothing is ever \
         downloaded automatically.",
        column![
            setting(
                "Enabled",
                toggler(dj.enabled)
                    .on_toggle(|v| Message::Settings(FormMessage::AutoDj(v)))
                    .into()
            ),
            setting(
                "Pick",
                pick_list(
                    [AutoDjStrategy::Similar, AutoDjStrategy::LibraryRandom],
                    Some(dj.strategy),
                    |v| Message::Settings(FormMessage::AutoDjStrategy(v))
                )
                .into()
            ),
            setting(
                "Add",
                pick_list(
                    [AutoDjMode::Songs, AutoDjMode::Albums],
                    Some(dj.mode),
                    |v| Message::Settings(FormMessage::AutoDjMode(v))
                )
                .into()
            ),
            setting(
                "Songs per batch",
                pick_list([5usize, 10, 20, 30], Some(dj.item_count), |v| {
                    Message::Settings(FormMessage::AutoDjCount(v))
                })
                .into()
            ),
            checkbox(dj.only_similar)
                .label("Only add similar music (stop rather than fall back to random)")
                .on_toggle(|v| Message::Settings(FormMessage::AutoDjOnlySimilar(v))),
        ]
        .spacing(12),
    );

    let lidarr_card = lidarr_card(form, settings, lidarr);
    let discovery = card(
        "Discovery",
        "Similar artists, genres and discographies come from ListenBrainz (listenbrainz.org). \
         Used for Auto DJ, artist pages and the side bar's Suggestions (artists similar to \
         what's playing that you don't have); only artist IDs are sent.",
        setting(
            "Use ListenBrainz for similar artists and artist details",
            toggler(settings.discovery.listenbrainz)
                .on_toggle(|v| Message::Settings(FormMessage::ListenBrainz(v)))
                .into(),
        ),
    );
    let lyrics = card(
        "Lyrics",
        "Synced lyrics come from your server when it has them. Otherwise they can be looked up \
         on LRCLIB (lrclib.net), sending the song's title, artist, album and length.",
        setting(
            "Look up lyrics on LRCLIB",
            toggler(settings.lyrics.lrclib)
                .on_toggle(|v| Message::Settings(FormMessage::LrcLib(v)))
                .into(),
        ),
    );

    let discord = card(
        "Discord",
        "Shows the artist, song and album on your Discord profile while music plays, to everyone \
         who can see it. Covers come from the Cover Art Archive (coverartarchive.org) by the \
         album's MusicBrainz ID. Albums that aren't found that way are looked up on MusicBrainz \
         (musicbrainz.org) by artist and title.",
        column![
            setting(
                "Show what you're playing on Discord",
                toggler(settings.discord.show_playing)
                    .on_toggle(|v| Message::Settings(FormMessage::Discord(v)))
                    .into(),
            ),
            presence.map(discord_status),
        ]
        .spacing(4),
    );

    page_scroll(
        page,
        column![
            widgets::heading("Settings"),
            server,
            lidarr_card,
            playback_card,
            auto_dj,
            discovery,
            lyrics,
            discord
        ]
        .spacing(20)
        .max_width(720),
    )
}

fn card<'a>(
    title: &'a str,
    description: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![widgets::section_title(title)].spacing(8);
    if !description.is_empty() {
        content = content.push(text(description).size(13).color(theme::MUTED));
    }
    container(content.push(Space::new().height(4)).push(body))
        .padding(20)
        .width(Fill)
        .style(theme::card)
        .into()
}

fn field<'a>(label: &'a str, input: Element<'a, Message>) -> Element<'a, Message> {
    column![text(label).size(13).color(theme::MUTED), input]
        .spacing(4)
        .into()
}

/// A setting's name with its control at the right edge.
pub fn setting<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).width(Fill), control]
        .spacing(16)
        .align_y(Alignment::Center)
        .into()
}

pub fn note<'a>(line: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(line).size(13).color(theme::MUTED).into()
}

fn discord_status<'a>(status: PresenceStatus) -> Element<'a, Message> {
    let (line, color) = match status {
        PresenceStatus::Connecting => ("Looking for Discord…".into(), theme::MUTED),
        PresenceStatus::Connected => ("Connected to Discord".into(), theme::SUCCESS),
        PresenceStatus::NotFound => (
            "Can't find Discord. Its desktop app has to be running on this computer. In Vesktop, \
             also turn on “Rich Presence” in Vesktop's own settings."
                .into(),
            theme::MUTED,
        ),
        PresenceStatus::Refused(reason) => (
            format!("Discord refused the connection: {reason}"),
            theme::DANGER,
        ),
    };
    text(line).size(13).color(color).into()
}

/// Songs are measured shortly before they play; this does all of them at once.
fn measure_library<'a>(levels: &LevelStore) -> Element<'a, Message> {
    let progress = levels.progress();
    let status = match progress {
        None => {
            let measured = format::count(levels.measured() as u64, "song", "songs");
            format!(
                "{measured} measured so far. The others are measured shortly before they play. \
                 Measuring them all now takes a while and downloads each one once."
            )
        }
        Some(progress) if progress.total == 0 => "Listing your songs…".into(),
        Some(progress) => format!("Measured {} of {} songs…", progress.done, progress.total),
    };
    let button = button(text(if progress.is_some() {
        "Stop"
    } else {
        "Measure"
    }))
    .padding([8, 20])
    .style(theme::pill)
    .on_press(Message::Settings(FormMessage::MeasureLibrary(
        progress.is_none(),
    )));
    row![
        column![text("Measure the whole library"), note(status)]
            .spacing(4)
            .width(Fill),
        button
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .into()
}

fn lidarr_card<'a>(
    form: &'a Form,
    settings: &'a Settings,
    options: Option<&'a AcquisitionOptions>,
) -> Element<'a, Message> {
    let status: Element<'a, Message> = match &form.lidarr_status {
        Status::Idle => Space::new().into(),
        Status::Connecting => text("Connecting…").color(theme::MUTED).into(),
        Status::Connected(version) => text(format!("Connected to {version}"))
            .color(theme::SUCCESS)
            .into(),
        Status::Failed(error) => text(error).color(theme::DANGER).into(),
    };
    let connect = (form.lidarr_status != Status::Connecting && !form.lidarr_url.trim().is_empty())
        .then_some(Message::Settings(FormMessage::LidarrConnect));
    let mut body = column![
        field(
            "Address",
            text_input("http://localhost:8686", &form.lidarr_url)
                .on_input(|v| Message::Settings(FormMessage::LidarrUrl(v)))
                .on_submit_maybe(connect.clone())
                .style(theme::input)
                .padding(10)
                .into()
        ),
        field(
            "API key",
            text_input("Lidarr → Settings → General → Security", &form.lidarr_key)
                .secure(true)
                .on_input(|v| Message::Settings(FormMessage::LidarrKey(v)))
                .on_submit_maybe(connect.clone())
                .style(theme::input)
                .padding(10)
                .into()
        ),
        row![
            button(text("Connect"))
                .padding([8, 20])
                .style(theme::pill)
                .on_press_maybe(connect),
            status
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    ]
    .spacing(12);

    if let Some(options) = options {
        let lidarr = &settings.lidarr;
        // Show what a request will actually use, defaults included.
        let effective = options.effective(
            lidarr.root_folder.as_deref(),
            lidarr.quality_profile_id,
            lidarr.metadata_profile_id,
        );
        let root = effective.root_folder;
        let find = |profiles: &[NamedOption], id: Option<i64>| {
            profiles
                .iter()
                .find(|p| Some(p.id) == id)
                .cloned()
                .map(Choice)
        };
        let quality = find(&options.quality_profiles, effective.quality_profile_id);
        let metadata = find(&options.metadata_profiles, effective.metadata_profile_id);
        let roots: Vec<String> = options
            .root_folders
            .iter()
            .map(|r| r.path.clone())
            .collect();
        body = body
            .push(Space::new().height(4))
            .push(text("When adding music").size(13).color(theme::MUTED))
            .push(setting(
                "Root folder",
                pick_list(roots, root, |v| {
                    Message::Settings(FormMessage::LidarrRootFolder(v))
                })
                .into(),
            ))
            .push(setting(
                "Quality profile",
                pick_list(
                    options
                        .quality_profiles
                        .iter()
                        .cloned()
                        .map(Choice)
                        .collect::<Vec<_>>(),
                    quality,
                    |v| Message::Settings(FormMessage::LidarrQuality(v)),
                )
                .into(),
            ))
            .push(setting(
                "Metadata profile",
                pick_list(
                    options
                        .metadata_profiles
                        .iter()
                        .cloned()
                        .map(Choice)
                        .collect::<Vec<_>>(),
                    metadata,
                    |v| Message::Settings(FormMessage::LidarrMetadata(v)),
                )
                .into(),
            ))
            .push(setting(
                "Search for requested albums right away",
                toggler(lidarr.search_on_request)
                    .on_toggle(|v| Message::Settings(FormMessage::LidarrSearchNow(v)))
                    .into(),
            ));
    }

    card(
        "Lidarr",
        "Optional. Shows what's missing on artist pages, lets you request it, and changes how \
         Lidarr monitors an artist. Nothing is downloaded that you didn't ask for.",
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_device_is_always_there_to_see() {
        let device = |name: &str, description: &str| AudioDevice {
            name: name.into(),
            description: description.into(),
        };
        let found = [
            device("pipewire/a", "Speakers"),
            device("pipewire/b", "Screen"),
            device("pipewire/c", "Screen"),
        ];
        let labels = |outputs: &[Output]| outputs.iter().map(Output::to_string).collect::<Vec<_>>();
        let mut playback = PlaybackSettings::default();

        let (all, chosen) = outputs(&playback, Some(&found));
        assert_eq!(chosen.name, None);
        assert_eq!(
            labels(&all),
            [
                "System default",
                "Speakers",
                "Screen (pipewire/b)",
                "Screen (pipewire/c)"
            ]
        );

        playback.audio_device = Some("pipewire/a".into());
        playback.audio_device_label = "Speakers".into();
        assert_eq!(outputs(&playback, Some(&found)).1.to_string(), "Speakers");
        // Unplugged.
        let (all, chosen) = outputs(&playback, Some(&found[1..2]));
        assert_eq!(chosen.to_string(), "Speakers (not connected)");
        assert_eq!(
            labels(&all),
            ["System default", "Screen", "Speakers (not connected)"]
        );
        playback.audio_device_label = "é".repeat(100);
        let label = outputs(&playback, None).1.to_string();
        assert_eq!(label, format!("{}…", "é".repeat(OUTPUT_CHARS - 1)));
        playback.audio_device_label = "Speakers".into();
        // Not looked up yet, so don't claim that.
        assert_eq!(outputs(&playback, None).1.to_string(), "Speakers");
    }
}
