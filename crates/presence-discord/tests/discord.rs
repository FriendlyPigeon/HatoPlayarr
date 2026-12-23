//! The real client against a pretend Discord, over the same kind of connection: a socket, or a
//! named pipe on Windows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use music_core::{Mbid, NowPlaying, PlayingAlbum, Presence, PresenceStatus};
use presence_discord::{CoverSources, Discord, Options, Timing};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{sleep, timeout};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HANDSHAKE: u32 = 0;
const MESSAGE: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

const SETTLE: Duration = Duration::from_millis(60);
const SPACING: Duration = Duration::from_millis(300);
const COVER: Duration = Duration::from_millis(500);
/// Long enough for anything that should happen, also on a busy computer.
const SOON: Duration = Duration::from_secs(10);
/// Long enough to be sure that nothing more comes.
const QUIET: Duration = Duration::from_millis(500);

const RELEASE: &str = "11111111-1111-4111-8111-111111111111";
const GROUP: &str = "22222222-2222-4222-8222-222222222222";
const OTHER_GROUP: &str = "33333333-3333-4333-8333-333333333333";

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

fn new_address() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        "hatoplayarr-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    if cfg!(windows) {
        format!(r"\\.\pipe\{name}").into()
    } else {
        std::env::temp_dir().join(name)
    }
}

struct FakeDiscord {
    address: PathBuf,
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

#[cfg(unix)]
impl FakeDiscord {
    fn start(address: PathBuf) -> Self {
        let _ = std::fs::remove_file(&address);
        let listener = tokio::net::UnixListener::bind(&address).unwrap();
        Self { address, listener }
    }

    async fn connection(&mut self) -> Box<dyn Stream> {
        Box::new(self.listener.accept().await.unwrap().0)
    }
}

#[cfg(unix)]
impl Drop for FakeDiscord {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.address);
    }
}

#[cfg(windows)]
impl FakeDiscord {
    fn start(address: PathBuf) -> Self {
        let next = Self::pipe(&address);
        Self { address, next }
    }

    fn pipe(address: &PathBuf) -> tokio::net::windows::named_pipe::NamedPipeServer {
        tokio::net::windows::named_pipe::ServerOptions::new()
            .create(address)
            .unwrap()
    }

    async fn connection(&mut self) -> Box<dyn Stream> {
        self.next.connect().await.unwrap();
        let next = Self::pipe(&self.address);
        Box::new(std::mem::replace(&mut self.next, next))
    }
}

/// The player, as Discord sees it.
struct Player(Box<dyn Stream>);

impl FakeDiscord {
    /// Lets the player in.
    async fn accept(&mut self) -> Player {
        let mut player = Player(timeout(SOON, self.connection()).await.unwrap());
        let (kind, hello) = player.read().await;
        assert_eq!(kind, HANDSHAKE);
        assert_eq!(hello, json!({ "v": 1, "client_id": "123" }));
        let ready = json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "v": 1 } });
        player.write(MESSAGE, &ready).await;
        player
    }
}

impl Player {
    async fn read(&mut self) -> (u32, Value) {
        timeout(SOON, async {
            let kind = self.0.read_u32_le().await.unwrap();
            let length = self.0.read_u32_le().await.unwrap();
            let mut message = vec![0; length as usize];
            self.0.read_exact(&mut message).await.unwrap();
            (kind, serde_json::from_slice(&message).unwrap())
        })
        .await
        .expect("a message from the player")
    }

    async fn write(&mut self, kind: u32, message: &Value) {
        self.try_write(kind, message).await.unwrap();
    }

    async fn try_write(&mut self, kind: u32, message: &Value) -> std::io::Result<()> {
        let message = message.to_string();
        self.0.write_u32_le(kind).await?;
        self.0.write_u32_le(message.len() as u32).await?;
        self.0.write_all(message.as_bytes()).await
    }

    /// What the profile shows next; `null` for nothing.
    async fn activity(&mut self) -> Value {
        let (kind, mut message) = self.read().await;
        assert_eq!(kind, MESSAGE);
        assert_eq!(message["cmd"], "SET_ACTIVITY");
        assert_eq!(message["args"]["pid"], std::process::id());
        assert!(message["nonce"].is_string());
        let answer = json!({ "cmd": "SET_ACTIVITY", "evt": null, "nonce": message["nonce"] });
        // The player may have hung up after its last update.
        let _ = self.try_write(MESSAGE, &answer).await;
        message["args"]["activity"].take()
    }

    async fn stays_quiet(&mut self) {
        let more = timeout(QUIET, self.0.read_u8()).await;
        assert!(more.is_err(), "nothing more was expected: {more:?}");
    }

    /// The player hung up.
    async fn gone(&mut self) {
        let end = timeout(SOON, self.0.read_u8()).await.unwrap();
        assert!(end.is_err(), "{end:?}");
    }
}

fn options(addresses: Vec<PathBuf>, web: Option<&MockServer>) -> Options {
    // Nothing listens on the discard port.
    let web = web.map_or("http://127.0.0.1:9".into(), MockServer::uri);
    Options {
        application_id: "123".into(),
        addresses,
        covers: CoverSources {
            musicbrainz: format!("{web}/ws/2/").parse().unwrap(),
            cover_art_archive: format!("{web}/").parse().unwrap(),
            retry: Duration::from_millis(20),
        },
        timing: Timing {
            settle: SETTLE,
            spacing: SPACING,
            cover: COVER,
            retry: Duration::from_millis(50),
            answer: Duration::from_millis(500),
        },
    }
}

async fn connected() -> (Discord, FakeDiscord, Player) {
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], None));
    let player = fake.accept().await;
    (discord, fake, player)
}

fn song(title: &str) -> NowPlaying {
    NowPlaying {
        title: title.into(),
        artist: "Artist".into(),
        album: None,
        started: SystemTime::now(),
        duration: Some(Duration::from_secs(200)),
    }
}

fn on_album(album: &str, release: Option<&str>, release_group: Option<&str>) -> NowPlaying {
    NowPlaying {
        album: Some(PlayingAlbum {
            title: album.into(),
            artist: "Artist".into(),
            release: release.map(Mbid::from),
            release_group: release_group.map(Mbid::from),
        }),
        ..song("Song")
    }
}

async fn status(discord: &Discord, wanted: impl Fn(&PresenceStatus) -> bool) {
    let start = Instant::now();
    while !wanted(&discord.status()) {
        assert!(start.elapsed() < SOON, "still {:?}", discord.status());
        sleep(Duration::from_millis(10)).await;
    }
}

async fn cover(web: &MockServer, of: &str, answer: ResponseTemplate, times: u64) {
    Mock::given(method("GET"))
        .and(path(format!("/{of}/front-500")))
        .respond_with(answer)
        .expect(times)
        .mount(web)
        .await;
}

fn found() -> ResponseTemplate {
    // Following this would fail the test: only its existence matters.
    ResponseTemplate::new(307).insert_header("location", "http://127.0.0.1:9/picture.jpg")
}

fn missing() -> ResponseTemplate {
    ResponseTemplate::new(404)
}

#[tokio::test]
async fn shows_a_song_until_its_paused() {
    let (discord, _fake, mut player) = connected().await;
    status(&discord, |status| *status == PresenceStatus::Connected).await;
    player.stays_quiet().await;

    let mut playing = song("Song");
    discord.show(Some(playing.clone()));
    let activity = player.activity().await;
    assert_eq!(activity["details"], "Artist - Song");
    assert_eq!(activity["type"], 2);
    let [start, end] = ["start", "end"].map(|at| activity["timestamps"][at].as_u64().unwrap());
    assert_eq!(end - start, 200_000);

    // Playback reports its position all the time, never quite evenly.
    for drift in [0, 900, 300, 1500] {
        let mut same = playing.clone();
        same.started += Duration::from_millis(drift);
        discord.show(Some(same));
    }
    player.stays_quiet().await;

    discord.show(None);
    assert_eq!(player.activity().await, Value::Null);
    discord.show(None);
    player.stays_quiet().await;

    playing.started += Duration::from_secs(30);
    discord.show(Some(playing.clone()));
    let resumed = player.activity().await;
    assert_eq!(resumed["timestamps"]["start"], start + 30_000);

    // Seeking ahead moves the start back.
    playing.started -= Duration::from_secs(60);
    discord.show(Some(playing));
    let seeked = player.activity().await;
    assert_eq!(seeked["timestamps"]["start"], start - 30_000);
}

#[tokio::test]
async fn skipping_through_songs_shows_only_the_last() {
    let (discord, _fake, mut player) = connected().await;
    for title in ["One", "Two", "Three", "Four"] {
        discord.show(Some(song(title)));
        sleep(SETTLE / 6).await;
    }
    assert_eq!(player.activity().await["details"], "Artist - Four");
    player.stays_quiet().await;
}

#[tokio::test]
async fn updates_keep_their_distance() {
    let (discord, _fake, mut player) = connected().await;
    discord.show(Some(song("One")));
    assert_eq!(player.activity().await["details"], "Artist - One");
    let first = Instant::now();
    // Each of these stays long enough to be shown, but comes too soon after the last update.
    for title in ["Two", "Three"] {
        discord.show(Some(song(title)));
        sleep(SETTLE + Duration::from_millis(30)).await;
    }
    assert_eq!(player.activity().await["details"], "Artist - Three");
    let apart = first.elapsed();
    assert!(apart > SPACING - Duration::from_millis(50), "{apart:?}");
}

#[tokio::test]
async fn discord_may_come_and_go() {
    let address = new_address();
    let discord = Discord::new(options(vec![new_address(), address.clone()], None));
    status(&discord, |status| *status == PresenceStatus::NotFound).await;
    discord.show(Some(song("Song")));

    // Started after the player.
    let mut fake = FakeDiscord::start(address.clone());
    let mut player = fake.accept().await;
    assert_eq!(player.activity().await["details"], "Artist - Song");
    status(&discord, |status| *status == PresenceStatus::Connected).await;

    // Closed.
    drop((player, fake));
    status(&discord, |status| *status == PresenceStatus::NotFound).await;
    discord.show(Some(song("Next")));

    // Back again.
    let mut fake = FakeDiscord::start(address);
    let mut player = fake.accept().await;
    assert_eq!(player.activity().await["details"], "Artist - Next");

    // Hanging up properly works too.
    player
        .write(CLOSE, &json!({ "code": 1000, "message": "Bye" }))
        .await;
    let mut player = fake.accept().await;
    assert_eq!(player.activity().await["details"], "Artist - Next");
}

#[tokio::test]
async fn a_stuck_discord_is_passed_over() {
    let stuck = FakeDiscord::start(new_address());
    let mut fake = FakeDiscord::start(new_address());
    let addresses = vec![stuck.address.clone(), fake.address.clone()];
    let discord = Discord::new(options(addresses, None));
    let asked = Instant::now();
    discord.show(Some(song("Song")));
    assert!(asked.elapsed() < Duration::from_millis(50));
    let mut player = fake.accept().await;
    assert_eq!(player.activity().await["details"], "Artist - Song");
}

#[tokio::test]
async fn being_refused_is_reported() {
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], None));
    let mut player = Player(fake.connection().await);
    player.read().await;
    let refusal = json!({ "code": 4000, "message": "Invalid Client ID" });
    player.write(CLOSE, &refusal).await;
    let refused = PresenceStatus::Refused("Invalid Client ID".into());
    status(&discord, |status| *status == refused).await;
}

#[tokio::test]
async fn turning_it_off_takes_the_song_away() {
    let (discord, _fake, mut player) = connected().await;
    discord.show(Some(song("Song")));
    assert!(player.activity().await.is_object());
    drop(discord);
    assert_eq!(player.activity().await, Value::Null);
    player.gone().await;
}

#[tokio::test]
async fn pings_are_answered() {
    let (_discord, _fake, mut player) = connected().await;
    player.write(PING, &json!({ "n": 1 })).await;
    assert_eq!(player.read().await, (PONG, json!({ "n": 1 })));
}

#[tokio::test]
async fn covers_are_found_by_id_once_per_album() {
    let web = MockServer::start().await;
    cover(&web, &format!("release/{RELEASE}"), missing(), 1).await;
    cover(&web, &format!("release-group/{GROUP}"), found(), 1).await;
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], Some(&web)));
    let mut player = fake.accept().await;

    let first = on_album("Album", Some(RELEASE), Some(GROUP));
    let second = NowPlaying {
        title: "Second".into(),
        ..first.clone()
    };
    let address = format!("{}/release-group/{GROUP}/front-500", web.uri());
    for song in [first, second] {
        discord.show(Some(song));
        let activity = player.activity().await;
        assert_eq!(activity["assets"]["large_image"], address);
        assert_eq!(activity["state"], "Album");
    }
}

fn group(id: &str, title: &str, credit: &str, artist: &str) -> Value {
    json!({
        "id": id, "title": title,
        "artist-credit": [{ "name": credit, "artist": { "name": artist } }]
    })
}

#[tokio::test]
async fn albums_without_an_id_are_looked_up_by_name() {
    let web = MockServer::start().await;
    let search = || {
        Mock::given(method("GET"))
            .and(path("/ws/2/release-group/"))
            .and(query_param(
                "query",
                r#"(releasegroup:"Album (Deluxe Edition)" OR releasegroup:"Album") AND artist:"Artist""#,
            ))
            .and(query_param("fmt", "json"))
    };
    // MusicBrainz is busy a lot.
    search()
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .expect(2)
        .mount(&web)
        .await;
    search()
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "release-groups": [
                group("44444444-4444-4444-8444-444444444444", "Album II", "Artist", "Artist"),
                group("55555555-5555-4555-8555-555555555555", "Album", "Artist Tribute", "Artist Tribute"),
                group(OTHER_GROUP, "Album", "Artist", "Artist"),
                group(RELEASE, "Album!", "Artist & Friends", "ARTIST"),
            ]
        })))
        .expect(1)
        .mount(&web)
        .await;
    cover(&web, &format!("release-group/{OTHER_GROUP}"), missing(), 1).await;
    cover(&web, &format!("release-group/{RELEASE}"), found(), 1).await;
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], Some(&web)));
    let mut player = fake.accept().await;

    discord.show(Some(on_album("Album (Deluxe Edition)", None, None)));
    let activity = player.activity().await;
    let address = format!("{}/release-group/{RELEASE}/front-500", web.uri());
    assert_eq!(activity["assets"]["large_image"], address);
    assert_eq!(activity["state"], "Album (Deluxe Edition)");
}

#[tokio::test]
async fn a_slow_cover_follows_the_song() {
    let web = MockServer::start().await;
    let slow = found().set_delay(COVER + Duration::from_millis(400));
    cover(&web, &format!("release/{RELEASE}"), slow, 1).await;
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], Some(&web)));
    let mut player = fake.accept().await;

    discord.show(Some(on_album("Album", Some(RELEASE), None)));
    let activity = player.activity().await;
    assert_eq!(activity["assets"]["large_image"], "icon");
    let activity = player.activity().await;
    let address = format!("{}/release/{RELEASE}/front-500", web.uri());
    assert_eq!(activity["assets"]["large_image"], address);
}

#[tokio::test]
async fn no_cover_means_the_icon() {
    let web = MockServer::start().await;
    cover(&web, &format!("release/{RELEASE}"), missing(), 1).await;
    Mock::given(path("/ws/2/release-group/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "release-groups": [] })))
        .expect(1)
        .mount(&web)
        .await;
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], Some(&web)));
    let mut player = fake.accept().await;
    for title in ["One", "Two"] {
        let mut song = on_album("Album", Some(RELEASE), None);
        song.title = title.into();
        discord.show(Some(song));
        assert_eq!(player.activity().await["assets"]["large_image"], "icon");
    }

    // Offline: the same, but it's looked up again next time.
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], None));
    let mut player = fake.accept().await;
    discord.show(Some(on_album("Album", Some(RELEASE), None)));
    assert_eq!(player.activity().await["assets"]["large_image"], "icon");
}

#[tokio::test]
async fn an_exact_title_beats_the_plain_album() {
    let web = MockServer::start().await;
    Mock::given(path("/ws/2/release-group/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "release-groups": [
                group(GROUP, "Album", "Artist", "Artist"),
                group(RELEASE, "Album (Bonus Edition)", "Artist", "Artist"),
            ]
        })))
        .mount(&web)
        .await;
    cover(&web, &format!("release-group/{RELEASE}"), found(), 1).await;
    let mut fake = FakeDiscord::start(new_address());
    let discord = Discord::new(options(vec![fake.address.clone()], Some(&web)));
    let mut player = fake.accept().await;
    discord.show(Some(on_album("Album (Bonus Edition)", None, None)));
    let address = format!("{}/release-group/{RELEASE}/front-500", web.uri());
    assert_eq!(player.activity().await["assets"]["large_image"], address);
}
