//! HatoPlayarr, a desktop music player: Navidrome for the library, Lidarr for getting new music.

// Without this, Windows opens a console next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod dialog;
mod downloads;
mod format;
mod icons;
mod images;
mod lyrics;
mod media_controls;
mod menu;
mod panels;
mod persist;
mod player_bridge;
mod pointer;
mod presence;
mod reorder;
mod router;
mod screens;
mod services;
mod settings;
mod source;
mod suggestions;
mod theme;
mod ui;
mod viewer;
mod waiting;
mod widgets;

use tracing_subscriber::EnvFilter;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,wgpu=warn,naga=warn,iced_wgpu=warn")),
        )
        .init();

    iced::application(app::App::boot, app::App::update, app::App::view)
        .title(app::App::title)
        .subscription(app::App::subscription)
        .theme(app::App::theme)
        .default_font(theme::FONT)
        .window_size((1320.0, 860.0))
        // Closing goes through `Message::CloseRequested`, which saves the queue first.
        .exit_on_close_request(false)
        .run()
}
