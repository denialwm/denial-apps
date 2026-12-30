//! Plays a notification's vibration while its strength is chosen, through
//! Phonewave's `hapticd`. Without one nothing moves.

use std::time::Duration;

use zbus::Connection;

/// What Android vibrates for a notification that asks for nothing special:
/// milliseconds, and whether the motor runs.
const NOTIFICATION: [(u32, bool); 3] = [(350, true), (250, false), (350, true)];

/// Vibrates like a notification at `strength`, 0 to 1.
pub async fn notification(strength: f64) -> zbus::Result<()> {
    if strength <= 0.0 {
        return Ok(());
    }
    let pattern = NOTIFICATION.map(|(ms, on)| (ms, if on { strength } else { 0.0 }));
    let length = NOTIFICATION.iter().map(|&(ms, _)| u64::from(ms)).sum();
    let bus = Connection::system().await?;
    bus.call_method(
        Some("org.hapticd"),
        "/org/hapticd/Haptics",
        Some("org.hapticd.Haptics1"),
        "PlayPattern",
        &("", pattern.to_vec()),
    )
    .await?;
    // hapticd stops what a connection plays when it leaves.
    async_io::Timer::after(Duration::from_millis(length)).await;
    Ok(())
}
