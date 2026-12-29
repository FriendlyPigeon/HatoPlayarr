//! HatoPlayarr, a desktop music player: Navidrome for the library, Lidarr for getting new music.

// Without this, Windows opens a console next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod artist_settings;
mod dialog;
mod downloads;
mod drag;
mod format;
mod icons;
mod images;
mod lyrics;
mod media_controls;
mod menu;
mod now_playing;
mod panels;
mod persist;
mod player_bridge;
mod pointer;
mod presence;
mod releases;
mod reorder;
mod router;
mod screens;
mod selection;
mod services;
mod settings;
mod source;
mod suggestions;
mod theme;
mod ui;
mod viewer;
mod waiting;
mod widgets;

use iced::window;
use tracing_subscriber::EnvFilter;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            // iced_winit would print every pixel of the window's icon.
            EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                EnvFilter::new("info,wgpu=warn,naga=warn,iced_wgpu=warn,iced_winit=warn")
            }),
        )
        .init();

    iced::application(app::App::boot, app::App::update, app::App::view)
        .title(app::App::title)
        .subscription(app::App::subscription)
        .theme(app::App::theme)
        .default_font(theme::FONT)
        .window(window_settings())
        .window_size((1320.0, 860.0))
        // Closing goes through `Message::CloseRequested`, which saves the queue first.
        .exit_on_close_request(false)
        .run()
}

fn window_settings() -> window::Settings {
    #[allow(unused_mut)] // where nothing below applies
    let mut settings = window::Settings {
        icon: window_icon(),
        ..window::Settings::default()
    };
    // Matches the launcher entry (hatoplayarr.desktop), which is where Wayland gets the icon.
    #[cfg(target_os = "linux")]
    {
        settings.platform_specific.application_id = "hatoplayarr".to_owned();
    }
    settings
}

/// For Windows and X11.
fn window_icon() -> Option<window::Icon> {
    let art = include_bytes!("../../../assets/pigeon_playarr_icon.png");
    let art = image::load_from_memory(art).ok()?;
    // It's pixel art, so enlarge it by whole pixels; the system would blur it.
    let (width, height) = (art.width() * 8, art.height() * 8);
    let large = art.resize_exact(width, height, image::imageops::FilterType::Nearest);
    window::icon::from_rgba(large.into_rgba8().into_raw(), width, height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_loads() {
        let (pixels, size) = window_icon().expect("an icon").into_raw();
        assert_eq!((size.width, size.height), (256, 256));
        assert_eq!(pixels.len(), 256 * 256 * 4);
    }
}
