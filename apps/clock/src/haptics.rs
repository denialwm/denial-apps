//! Optional non-blocking haptic clicks through Phonewave's `hapticd`.
//! Silently becomes a no-op on desktop systems where `hapticd` is absent.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use zbus::proxy::{Builder as ProxyBuilder, CacheProperties};
use zbus::{Connection, Proxy};

const SERVICE: &str = "org.hapticd";
const PATH: &str = "/org/hapticd/Haptics";
const INTERFACE: &str = "org.hapticd.Haptics1";
const MAX_AGE: Duration = Duration::from_millis(160);
const RETRY_BACKOFF: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    Tick,
    Click,
}

struct Request {
    tap: Tap,
    created: Instant,
}

#[derive(Clone)]
pub struct Haptics {
    sender: async_channel::Sender<Request>,
    strength: Arc<AtomicU8>,
}

impl Haptics {
    pub fn start(strength: u8) -> (Self, impl std::future::Future<Output = ()> + Send + 'static) {
        let (sender, receiver) = async_channel::bounded(4);
        let strength = Arc::new(AtomicU8::new(strength.min(200)));
        let handle = Self {
            sender,
            strength: strength.clone(),
        };
        (handle, run(receiver, strength))
    }

    pub fn set_strength(&self, percent: u8) {
        self.strength.store(percent.min(200), Ordering::Relaxed);
    }

    pub fn tick(&self) {
        self.send(Tap::Tick);
    }

    pub fn click(&self) {
        self.send(Tap::Click);
    }

    fn send(&self, tap: Tap) {
        if self.strength.load(Ordering::Relaxed) == 0 {
            return;
        }
        let _ = self.sender.try_send(Request {
            tap,
            created: Instant::now(),
        });
    }
}

async fn run(receiver: async_channel::Receiver<Request>, strength: Arc<AtomicU8>) {
    let mut connection: Option<Connection> = None;
    let mut proxy: Option<Proxy<'static>> = None;
    let mut retry_after = Instant::now();

    while let Ok(request) = receiver.recv().await {
        let now = Instant::now();
        if now < retry_after || now.duration_since(request.created) > MAX_AGE {
            continue;
        }
        let percent = strength.load(Ordering::Relaxed);
        if percent == 0 {
            continue;
        }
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
            let factor = f64::from(percent) / 100.0;
            let (ms, level) = match request.tap {
                Tap::Tick => (10u32, (0.28 * factor).min(1.0)),
                Tap::Click => (16u32, (0.48 * factor).min(1.0)),
            };
            let _: u64 = active.call("PlayPattern", &("", vec![(ms, level)])).await?;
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
