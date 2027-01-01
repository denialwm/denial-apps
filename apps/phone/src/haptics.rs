//! Optional haptic feedback through Phonewave's `hapticd` on the system D-Bus
//! (`org.hapticd.Haptics1`). Runs on a background task over a persistent
//! connection so UI taps never block, and respects Denial's vibration strength
//! setting (0 disables vibration).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use zbus::proxy::CacheProperties;
use zbus::{Connection, Proxy, proxy::Builder as ProxyBuilder};

const SERVICE: &str = "org.hapticd";
const PATH: &str = "/org/hapticd/Haptics";
const INTERFACE: &str = "org.hapticd.Haptics1";
/// Stale tap requests older than this are dropped rather than played late.
const MAX_AGE: Duration = Duration::from_millis(160);
/// Minimum interval between consecutive taps so rapid presses stay crisp.
const TAP_GAP: Duration = Duration::from_millis(18);
/// Backoff when `hapticd` is unavailable (e.g. on a desktop workstation).
const RETRY_BACKOFF: Duration = Duration::from_secs(5);
/// Re-query stored actuator effects at most this often when none were found.
const LIST_AGAIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Haptic {
    Prewarm,
    /// Light, snappy feedback for keypad digits and backspace.
    Tick,
    /// Firmer confirmation for Call and primary buttons.
    Click,
    /// Stronger detent for long-press actions (0 -> +, clear all).
    HeavyClick,
}

impl Haptic {
    fn effect(self) -> Option<&'static str> {
        match self {
            Haptic::Tick => Some("tick"),
            Haptic::Click => Some("click"),
            Haptic::HeavyClick => Some("heavy-click"),
            Haptic::Prewarm => None,
        }
    }

    fn pattern(self) -> &'static [(u32, f64)] {
        match self {
            Haptic::Prewarm => &[],
            Haptic::Tick => &[(12, 0.30)],
            Haptic::Click => &[(18, 0.50)],
            Haptic::HeavyClick => &[(26, 0.75)],
        }
    }
}

struct Request {
    kind: Haptic,
    created: Instant,
}

/// Non-blocking handle for triggering haptic pulses from UI handlers.
#[derive(Clone)]
pub struct Haptics {
    sender: async_channel::Sender<Request>,
    strength: Arc<AtomicU8>,
}

impl Haptics {
    /// Creates the client and its background driver future. Run the returned
    /// future on an executor (such as `cx.background_spawn`) for the life of
    /// the window.
    pub fn start(strength: u8) -> (Self, impl std::future::Future<Output = ()> + Send + 'static) {
        let (sender, receiver) = async_channel::bounded(4);
        let strength = Arc::new(AtomicU8::new(strength.min(200)));
        let handle = Self {
            sender,
            strength: strength.clone(),
        };
        handle.play(Haptic::Prewarm);
        (handle, run(receiver, strength))
    }

    /// Updates the user's vibration strength percent (`0..=200`; `0` is off).
    pub fn set_strength(&self, percent: u8) {
        self.strength.store(percent.min(200), Ordering::Relaxed);
    }

    pub fn play(&self, kind: Haptic) {
        if kind != Haptic::Prewarm && self.strength.load(Ordering::Relaxed) == 0 {
            return;
        }
        let _ = self.sender.try_send(Request {
            kind,
            created: Instant::now(),
        });
    }

    pub fn tick(&self) {
        self.play(Haptic::Tick);
    }

    pub fn heavy(&self) {
        self.play(Haptic::HeavyClick);
    }
}

fn scaled_pattern(kind: Haptic, percent: u8) -> Vec<(u32, f64)> {
    let factor = f64::from(percent) / 100.0;
    kind.pattern()
        .iter()
        .map(|&(ms, level)| (ms, (level * factor).min(1.0)))
        .collect()
}

fn effect_intensity(percent: u8) -> f64 {
    (f64::from(percent) / 100.0).min(1.0)
}

async fn list_effects(proxy: &Proxy<'_>) -> HashSet<String> {
    match proxy.call::<_, _, Vec<String>>("ListEffects", &("",)).await {
        Ok(names) => names.into_iter().collect(),
        Err(_) => HashSet::new(),
    }
}

async fn run(receiver: async_channel::Receiver<Request>, strength: Arc<AtomicU8>) {
    let mut connection: Option<Connection> = None;
    let mut proxy: Option<Proxy<'static>> = None;
    let mut effects: Option<HashSet<String>> = None;
    let mut retry_after = Instant::now();
    let mut last_tap: Option<Instant> = None;
    let mut listed_at = Instant::now();

    while let Ok(request) = receiver.recv().await {
        let now = Instant::now();
        if now < retry_after {
            continue;
        }
        if request.kind != Haptic::Prewarm {
            if now.duration_since(request.created) > MAX_AGE {
                continue;
            }
            if last_tap.is_some_and(|last| now.duration_since(last) < TAP_GAP) {
                continue;
            }
        }
        let result = async {
            if connection.as_ref().is_none_or(Connection::is_closed) {
                proxy = None;
                effects = None;
                connection = Some(Connection::system().await?);
            }
            let active_proxy = match proxy.as_ref() {
                Some(active) => active,
                None => {
                    let created = ProxyBuilder::<Proxy<'static>>::new(connection.as_ref().unwrap())
                        .destination(SERVICE)?
                        .path(PATH)?
                        .interface(INTERFACE)?
                        .cache_properties(CacheProperties::No)
                        .build()
                        .await?;
                    proxy.insert(created)
                }
            };
            if request.kind == Haptic::Prewarm {
                let _: u32 = active_proxy.get_property("MaxDurationMs").await?;
                effects = Some(list_effects(active_proxy).await);
                listed_at = Instant::now();
                return zbus::Result::Ok(());
            }
            let percent = strength.load(Ordering::Relaxed);
            if percent == 0 || request.created.elapsed() > MAX_AGE {
                return Ok(());
            }
            let wanted = request
                .kind
                .effect()
                .filter(|name| effects.as_ref().is_some_and(|set| set.contains(*name)));
            let played = match wanted {
                Some(name) => active_proxy
                    .call::<_, _, u64>("PlayEffect", &("", name, effect_intensity(percent)))
                    .await
                    .inspect_err(|_| {
                        if let Some(set) = effects.as_mut() {
                            set.remove(name);
                        }
                    })
                    .ok(),
                None => None,
            };
            if played.is_none() {
                let _: u64 = active_proxy
                    .call("PlayPattern", &("", scaled_pattern(request.kind, percent)))
                    .await?;
            }
            if request.kind.effect().is_some()
                && wanted.is_none()
                && listed_at.elapsed() >= LIST_AGAIN
            {
                effects = Some(list_effects(active_proxy).await);
                listed_at = Instant::now();
            }
            last_tap = Some(Instant::now());
            zbus::Result::Ok(())
        }
        .await;
        if result.is_err() {
            proxy = None;
            connection = None;
            retry_after = Instant::now() + RETRY_BACKOFF;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_pattern_and_clamps_intensity() {
        assert_eq!(scaled_pattern(Haptic::Tick, 100), vec![(12, 0.30)]);
        assert_eq!(scaled_pattern(Haptic::Tick, 50), vec![(12, 0.15)]);
        assert_eq!(scaled_pattern(Haptic::HeavyClick, 200), vec![(26, 1.0)]);
        assert_eq!(effect_intensity(50), 0.5);
        assert_eq!(effect_intensity(200), 1.0);
    }
}
