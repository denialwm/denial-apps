//! Single-instance D-Bus name `org.denialwm.Clock` for the Clock UI window.
//! A second `clock` invocation forwards its activation token (and whether
//! `--ringing` was passed) to the running window and exits.

use async_channel::Sender;

pub const NAME: &str = "org.denialwm.Clock";
pub const PATH: &str = "/org/denialwm/Clock";

pub struct Open {
    pub ringing: bool,
    pub token: String,
}

pub struct Opener(pub Sender<Open>);

#[zbus::interface(name = "org.denialwm.ClockApp1")]
impl Opener {
    async fn open(&self, ringing: bool, token: String) {
        let _ = self.0.send(Open { ringing, token }).await;
    }
}

#[zbus::proxy(
    interface = "org.denialwm.ClockApp1",
    default_service = "org.denialwm.Clock",
    default_path = "/org/denialwm/Clock"
)]
pub trait Instance {
    fn open(&self, ringing: bool, token: &str) -> zbus::Result<()>;
}
