//! What `denial-packages` says over D-Bus, and its client: shared by the
//! service, its notifier and Packages.

mod types;

pub use types::{Change, Details, Found, Kind, Plan};

/// The service's name and path on the system bus.
pub const NAME: &str = "org.denialwm.Packages1";
pub const PATH: &str = "/org/denialwm/Packages1";

/// Denial's own repositories.
pub const OURS: [&str; 3] = ["denial", "denial-phone", "droidloom"];

/// What `Apply` says when the repositories moved since the plan was made.
pub const CHANGED: &str = "The repositories changed since this was planned";

/// `org.denialwm.Packages1`; see the service's README.
#[zbus::proxy(
    interface = "org.denialwm.Packages1",
    default_service = "org.denialwm.Packages1",
    default_path = "/org/denialwm/Packages1"
)]
pub trait Packages1 {
    fn refresh(&self) -> zbus::Result<()>;
    fn search(&self, query: &str) -> zbus::Result<Vec<Found>>;
    fn lookup(&self, names: &[&str]) -> zbus::Result<Vec<Found>>;
    fn installed(&self) -> zbus::Result<Vec<Found>>;
    /// The installed package that owns the file at `path`; empty when none
    /// does.
    fn owner(&self, path: &str) -> zbus::Result<String>;
    fn details(&self, name: &str) -> zbus::Result<Details>;
    fn plan(&self, kind: &str, names: &[&str]) -> zbus::Result<Plan>;
    /// Answers once Polkit allowed it and the change has begun: give it as
    /// long as the sign-in dialog may stay open.
    fn apply(&self, kind: &str, names: &[&str], approved: &Plan) -> zbus::Result<()>;
    #[zbus(property)]
    fn busy(&self) -> zbus::Result<bool>;
    #[zbus(signal)]
    fn progress(
        &self,
        stage: String,
        package: String,
        percent: u32,
        current: u32,
        total: u32,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn message(&self, text: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn finished(&self, ok: bool, text: String, changed: Vec<String>) -> zbus::Result<()>;
}
