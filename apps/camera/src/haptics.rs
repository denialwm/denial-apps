//! Optional non-blocking haptic feedback for Camera through Phonewave's
//! `hapticd` (`org.hapticd`, `/org/hapticd/Haptics`, `org.hapticd.Haptics1`).
//! Silently becomes a no-op on desktop systems where `hapticd` is absent.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use zbus::proxy::{Builder as ProxyBuilder, CacheProperties};
use zbus::{Connection, Proxy};

const SERVICE: &str = "org.hapticd";
const PATH: &str = "/org/hapticd/Haptics";
const INTERFACE: &str = "org.hapticd.Haptics1";
const MAX_AGE: Duration = Duration::from_millis(160);
const RETRY_BACKOFF: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    Shutter,
    Tick,
    FocusLock,
    LevelSnap,
    RecordStart,
    RecordStop,
}

struct Request {
    effect: Effect,
    created: Instant,
}

#[derive(Clone)]
pub struct Haptics {
    sender: async_channel::Sender<Request>,
    strength: Arc<AtomicU8>,
    enabled: Arc<AtomicBool>,
}

impl Haptics {
    /// Creates a non-blocking haptics client and its background driver future.
    /// `strength` comes from `denial_look::Look::load().vibration_strength`
    /// (`0..=200`), and `enabled` comes from `Prefs::shutter_haptics`.
    pub fn start(
        strength: u8,
        enabled: bool,
    ) -> (Self, impl Future<Output = ()> + Send + 'static) {
        let (sender, receiver) = async_channel::bounded(4);
        let strength = Arc::new(AtomicU8::new(strength.min(200)));
        let enabled = Arc::new(AtomicBool::new(enabled));
        let handle = Self {
            sender,
            strength: strength.clone(),
            enabled: enabled.clone(),
        };
        (handle, run(receiver, strength, enabled))
    }

    pub fn set_strength(&self, percent: u8) {
        self.strength.store(percent.min(200), Ordering::Relaxed);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn shutter(&self) {
        self.send(Effect::Shutter);
    }

    pub fn tick(&self) {
        self.send(Effect::Tick);
    }

    pub fn focus_lock(&self) {
        self.send(Effect::FocusLock);
    }

    pub fn level_snap(&self) {
        self.send(Effect::LevelSnap);
    }

    pub fn record_start(&self) {
        self.send(Effect::RecordStart);
    }

    pub fn record_stop(&self) {
        self.send(Effect::RecordStop);
    }

    fn send(&self, effect: Effect) {
        if !self.enabled.load(Ordering::Relaxed) || self.strength.load(Ordering::Relaxed) == 0 {
            return;
        }
        let _ = self.sender.try_send(Request {
            effect,
            created: Instant::now(),
        });
    }
}

fn pattern(effect: Effect, percent: u8) -> Vec<(u32, f64)> {
    let factor = f64::from(percent) / 100.0;
    let level = |base: f64| (base * factor).clamp(0.0, 1.0);
    match effect {
        Effect::Shutter => vec![(18, level(0.56))],
        Effect::Tick => vec![(10, level(0.28))],
        Effect::FocusLock => vec![(12, level(0.36))],
        Effect::LevelSnap => vec![(8, level(0.24))],
        Effect::RecordStart => vec![(14, level(0.45)), (32, 0.0), (18, level(0.56))],
        Effect::RecordStop => vec![(22, level(0.52))],
    }
}

async fn run(
    receiver: async_channel::Receiver<Request>,
    strength: Arc<AtomicU8>,
    enabled: Arc<AtomicBool>,
) {
    let mut connection: Option<Connection> = None;
    let mut proxy: Option<Proxy<'static>> = None;
    let mut retry_after = Instant::now();

    while let Ok(request) = receiver.recv().await {
        let now = Instant::now();
        if now < retry_after || now.duration_since(request.created) > MAX_AGE {
            continue;
        }
        if !enabled.load(Ordering::Relaxed) {
            continue;
        }
        let percent = strength.load(Ordering::Relaxed);
        if percent == 0 {
            continue;
        }
        let steps = pattern(request.effect, percent);
        let res = async {
            if connection.as_ref().is_none_or(Connection::is_closed) {
                proxy = None;
                connection = Some(Connection::system().await?);
            }
            let active = match proxy.as_ref() {
                Some(p) => p,
                None => {
                    let built = ProxyBuilder::<Proxy<'static>>::new(connection.as_ref().unwrap())
                        .destination(SERVICE)?
                        .path(PATH)?
                        .interface(INTERFACE)?
                        .cache_properties(CacheProperties::No)
                        .build()
                        .await?;
                    proxy.insert(built)
                }
            };
            let _: u64 = active.call("PlayPattern", &("", steps)).await?;
            zbus::Result::Ok(())
        }
        .await;
        if res.is_err() {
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
    fn patterns_scale_and_clamp() {
        let half = pattern(Effect::Shutter, 50);
        assert_eq!(half.len(), 1);
        assert!((half[0].1 - 0.28).abs() < 1e-6);

        let double = pattern(Effect::Shutter, 200);
        assert_eq!(double[0].1, 1.0);

        let rec = pattern(Effect::RecordStart, 100);
        assert_eq!(rec.len(), 3);
        assert_eq!(rec[1].1, 0.0);
    }

    #[test]
    fn disabled_or_zero_strength_does_not_queue() {
        let (h, _fut) = Haptics::start(100, false);
        h.shutter();
        assert!(h.sender.is_empty());

        h.set_enabled(true);
        h.set_strength(0);
        h.tick();
        assert!(h.sender.is_empty());

        h.set_strength(100);
        h.focus_lock();
        assert_eq!(h.sender.len(), 1);
    }
}
