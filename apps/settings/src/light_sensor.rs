//! Whether the device reads the light around it: steinerd knows.

use std::sync::atomic::{AtomicBool, Ordering};

static PRESENT: AtomicBool = AtomicBool::new(false);

/// Asks steinerd; a device without it has no light sensor to follow.
pub async fn probe() {
    PRESENT.store(read().await.unwrap_or(false), Ordering::Relaxed);
}

pub fn present() -> bool {
    PRESENT.load(Ordering::Relaxed)
}

async fn read() -> zbus::Result<bool> {
    let bus = zbus::Connection::system().await?;
    zbus::Proxy::new(
        &bus,
        "org.steinerd",
        "/org/steinerd",
        "org.steinerd.Sensors1",
    )
    .await?
    .get_property("HasLight")
    .await
}
