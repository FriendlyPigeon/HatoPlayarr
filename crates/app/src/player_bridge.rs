//! Feeds the player controller's broadcast events into iced as a subscription.

use std::hash::{Hash, Hasher};

use iced::Subscription;
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};
use player::{PlayerEvent, PlayerHandle};
use tokio::sync::broadcast::error::RecvError;

/// There's one player per app, so every bridge hashes the same: iced keeps the subscription
/// running across view updates instead of restarting it.
#[derive(Clone)]
struct Bridge(PlayerHandle);

impl Hash for Bridge {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "player-bridge".hash(state);
    }
}

pub fn events(handle: &PlayerHandle) -> Subscription<PlayerEvent> {
    Subscription::run_with(Bridge(handle.clone()), stream)
}

fn stream(bridge: &Bridge) -> impl Stream<Item = PlayerEvent> + use<> {
    let handle = bridge.0.clone();
    iced::stream::channel(128, async move |mut output: mpsc::Sender<PlayerEvent>| {
        let mut events = handle.subscribe();
        // Anything that happened before we subscribed is covered by the current snapshot.
        if output
            .send(PlayerEvent::Changed(handle.snapshot()))
            .await
            .is_err()
        {
            return;
        }
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                // Fell behind (UI busy): the snapshot has everything except transient events.
                Err(RecvError::Lagged(_)) => PlayerEvent::Changed(handle.snapshot()),
                Err(RecvError::Closed) => return,
            };
            if output.send(event).await.is_err() {
                return;
            }
        }
    })
}
