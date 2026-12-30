//! `org.denialwm.Packages1` on the system bus: what Packages and the
//! notifier ask for.
//!
//! Reading needs no permission: searching, details, the installed packages,
//! refreshing the service's own copy of the databases, planning, and the
//! phone's boot images. Apply changes the system: Polkit's
//! `org.denialwm.packages.change` decides, and Denial's agent asks for the
//! password every time; BootFlash and BootRestore write a boot partition,
//! under `org.denialwm.packages.flash`. Apply answers once
//! Polkit allowed it and the change has begun, so a caller gives it as long
//! as the dialog may stay open (five minutes), and stays connected until
//! then: Polkit asks about the caller. Progress, Message and Finished tell
//! the rest, and the change runs to its end whoever closes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures_lite::future;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedFd, Value};
use zbus::{Connection, fdo, interface, proxy};

use crate::boot;
use crate::pacman::{self, Conf, Reader, Report};
use denial_packages::{Boot, Details, Found, Kind, Plan};

pub use denial_packages::{NAME, PATH};
const CHANGE: &str = "org.denialwm.packages.change";
const FLASH: &str = "org.denialwm.packages.flash";

/// A change, run on its own thread once Polkit allowed it: the packages it
/// changed, or why it failed.
type Work = Box<dyn FnOnce(Arc<Emitter>) -> Result<Vec<String>, String> + Send>;

type Job = Box<dyn FnOnce(&mut Reader) + Send>;

pub struct Service {
    conf: Conf,
    reader: async_channel::Sender<Job>,
    busy: Arc<AtomicBool>,
    /// The session service plans and never changes anything.
    session: bool,
    last_call: Arc<Mutex<Instant>>,
}

impl Service {
    /// Starts the thread that owns the copy's libalpm handle.
    pub fn new(
        conf: Conf,
        copy: PathBuf,
        session: bool,
        busy: Arc<AtomicBool>,
        last_call: Arc<Mutex<Instant>>,
    ) -> Result<Service, String> {
        let (sender, jobs) = async_channel::unbounded::<Job>();
        let (started, start) = std::sync::mpsc::channel();
        let reader_conf = conf.clone();
        // libalpm's handle stays on the thread that made it.
        std::thread::Builder::new()
            .name("reader".into())
            .spawn(move || {
                let mut reader = match Reader::new(reader_conf, copy, !session) {
                    Ok(reader) => {
                        let _ = started.send(Ok(()));
                        reader
                    }
                    Err(error) => {
                        let _ = started.send(Err(error));
                        return;
                    }
                };
                while let Ok(job) = jobs.recv_blocking() {
                    job(&mut reader);
                }
            })
            .map_err(|error| format!("starting the reader: {error}"))?;
        start
            .recv()
            .map_err(|_| "the reader stopped".to_owned())??;
        Ok(Service {
            conf,
            reader: sender,
            busy,
            session,
            last_call,
        })
    }

    /// Runs `work` on the reader thread.
    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Reader) -> Result<T, String> + Send + 'static,
    ) -> fdo::Result<T> {
        *self.last_call.lock().expect("not poisoned") = Instant::now();
        let (reply, answer) = async_channel::bounded(1);
        self.reader
            .send(Box::new(move |reader| {
                let _ = reply.send_blocking(work(reader));
            }))
            .await
            .map_err(|_| fdo::Error::Failed("the reader stopped".into()))?;
        answer
            .recv()
            .await
            .map_err(|_| fdo::Error::Failed("the reader stopped".into()))?
            .map_err(fdo::Error::Failed)
    }

    /// A call keeps the service from leaving.
    fn touch(&self) {
        *self.last_call.lock().expect("not poisoned") = Instant::now();
    }

    /// Starts `work` once Polkit's `action` allows the caller, one change
    /// at a time. Answers once it has begun; Progress, Message and
    /// Finished tell the rest, and it runs to its end whoever closes.
    async fn start(
        &self,
        header: &Header<'_>,
        connection: &Connection,
        emitter: &SignalEmitter<'_>,
        action: &'static str,
        work: Work,
    ) -> fdo::Result<()> {
        self.touch();
        if self.session {
            return Err(fdo::Error::AccessDenied(
                "the session service never changes anything".into(),
            ));
        }
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::Failed("no sender".into()))?
            .to_string();
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(fdo::Error::Failed("another change is running".into()));
        }
        let _ = self.busy_changed(emitter).await;
        if let Err(error) = authorize(connection, &sender, action).await {
            self.busy.store(false, Ordering::SeqCst);
            let _ = self.busy_changed(emitter).await;
            return Err(fdo::Error::AccessDenied(error));
        }
        let connection = connection.clone();
        let busy = self.busy.clone();
        std::thread::Builder::new()
            .name("change".into())
            .spawn(move || {
                let emitter = SignalEmitter::new(&connection, PATH).expect("a valid path");
                // Held until the change is over: the phone does not
                // suspend, the system does not shut down under it.
                let _inhibitor = future::block_on(inhibit(&connection));
                let report = Arc::new(Emitter::new(connection.clone()));
                let (ok, text, changed) = match work(report) {
                    Ok(changed) => (true, String::new(), changed),
                    Err(error) => {
                        eprintln!("denial-packages: the change failed: {error}");
                        (false, error, Vec::new())
                    }
                };
                future::block_on(async {
                    let _ = Service::finished(&emitter, ok, &text, changed).await;
                    busy.store(false, Ordering::SeqCst);
                    if let Ok(service) = connection
                        .object_server()
                        .interface::<_, Service>(PATH)
                        .await
                    {
                        let _ = service.get().await.busy_changed(&emitter).await;
                    }
                });
            })
            .map_err(|error| {
                self.busy.store(false, Ordering::SeqCst);
                fdo::Error::Failed(format!("starting the change: {error}"))
            })?;
        Ok(())
    }
}

/// Runs `work` on a thread of its own: reading a boot partition takes a
/// moment, and the reader stays free meanwhile.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> fdo::Result<T> {
    let (reply, answer) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = reply.send_blocking(work());
    });
    answer
        .recv()
        .await
        .map_err(|_| fdo::Error::Failed("stopped".into()))?
        .map_err(fdo::Error::Failed)
}

#[interface(name = "org.denialwm.Packages1")]
impl Service {
    /// Downloads the repositories' databases into the service's copy; at
    /// most once a minute.
    async fn refresh(&self) -> fdo::Result<()> {
        self.read(|reader| reader.refresh()).await
    }

    async fn search(&self, query: String) -> fdo::Result<Vec<Found>> {
        self.read(move |reader| reader.search(&query)).await
    }

    /// These packages, as Search finds them: what Packages found by an
    /// app's name or keywords.
    async fn lookup(&self, names: Vec<String>) -> fdo::Result<Vec<Found>> {
        self.read(move |reader| reader.lookup(&names)).await
    }

    /// The packages installed on their own, not for another one.
    async fn installed(&self) -> fdo::Result<Vec<Found>> {
        self.read(|reader| reader.installed()).await
    }

    /// The installed package that owns the file at `path`; empty when none
    /// does. Settings asks it of an app's desktop entry.
    async fn owner(&self, path: String) -> fdo::Result<String> {
        self.read(move |reader| reader.owner(&path)).await
    }

    async fn details(&self, name: String) -> fdo::Result<Details> {
        self.read(move |reader| reader.details(&name)).await
    }

    /// What `kind` ("upgrade", "install" or "remove") of `names` would do.
    /// An install upgrades the system with it.
    async fn plan(&self, kind: String, names: Vec<String>) -> fdo::Result<Plan> {
        let kind = parse_kind(&kind)?;
        self.read(move |reader| reader.plan(kind, &names)).await
    }

    /// Runs the change `approved` showed, once Polkit allows it. Stops with
    /// nothing changed when it would now do anything else.
    async fn apply(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        kind: String,
        names: Vec<String>,
        approved: Plan,
    ) -> fdo::Result<()> {
        let kind = parse_kind(&kind)?;
        let conf = self.conf.clone();
        let work: Work =
            Box::new(move |report| pacman::apply(&conf, kind, &names, &approved, report));
        self.start(&header, connection, &emitter, CHANGE, work)
            .await
    }

    /// The phone's boot images, as phonewave-boot sees them; an empty
    /// `device` where it is not installed.
    async fn boot_status(&self) -> fdo::Result<Boot> {
        self.touch();
        blocking(|| boot::query("status")).await
    }

    /// The same, after downloading the signed list of boot images.
    async fn boot_check(&self) -> fdo::Result<Boot> {
        self.touch();
        blocking(|| boot::query("check")).await
    }

    /// Writes `release` of the list to the running slot's `part` ("boot" or
    /// "init_boot"), once Polkit allows it. Progress reports the stages
    /// download, verify, save, write and check; Finished names `part`.
    async fn boot_flash(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        part: String,
        release: String,
    ) -> fdo::Result<()> {
        let part = boot::part_name(&part)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no such partition: {part}")))?;
        let work: Work = Box::new(move |report| {
            boot::change(&["flash", part, &release], &|stage, percent| {
                report.progress(stage, part, percent, 0, 0)
            })
            .map(|()| vec![part.to_owned()])
        });
        self.start(&header, connection, &emitter, FLASH, work).await
    }

    /// Writes back the image the last update of `part` replaced.
    async fn boot_restore(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        part: String,
    ) -> fdo::Result<()> {
        let part = boot::part_name(&part)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no such partition: {part}")))?;
        let work: Work = Box::new(move |report| {
            boot::change(&["restore", part], &|stage, percent| {
                report.progress(stage, part, percent, 0, 0)
            })
            .map(|()| vec![part.to_owned()])
        });
        self.start(&header, connection, &emitter, FLASH, work).await
    }

    /// A change is running.
    #[zbus(property)]
    async fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// `stage`: "refresh", "download", "install", "remove", "hooks" or
    /// "done"; `percent` covers the stage, `current` of `total` counts its
    /// packages or hooks.
    #[zbus(signal)]
    async fn progress(
        emitter: &SignalEmitter<'_>,
        stage: &str,
        package: &str,
        percent: u32,
        current: u32,
        total: u32,
    ) -> zbus::Result<()>;

    /// A line pacman would print: a scriptlet's output, a warning.
    #[zbus(signal)]
    async fn message(emitter: &SignalEmitter<'_>, text: &str) -> zbus::Result<()>;

    /// The change is over. `text` says why it failed; `changed` names the
    /// packages it added, upgraded or removed.
    #[zbus(signal)]
    async fn finished(
        emitter: &SignalEmitter<'_>,
        ok: bool,
        text: &str,
        changed: Vec<String>,
    ) -> zbus::Result<()>;
}

fn parse_kind(kind: &str) -> fdo::Result<Kind> {
    Kind::parse(kind).ok_or_else(|| fdo::Error::InvalidArgs(format!("no such change: {kind}")))
}

#[proxy(
    interface = "org.freedesktop.PolicyKit1.Authority",
    default_service = "org.freedesktop.PolicyKit1",
    default_path = "/org/freedesktop/PolicyKit1/Authority"
)]
trait Authority {
    fn check_authorization(
        &self,
        subject: &(&str, HashMap<&str, Value<'_>>),
        action_id: &str,
        details: HashMap<&str, &str>,
        flags: u32,
        cancellation_id: &str,
    ) -> zbus::Result<(bool, bool, HashMap<String, String>)>;
}

/// Whether Polkit lets the caller do `action`; its agent asks the user.
async fn authorize(connection: &Connection, sender: &str, action: &str) -> Result<(), String> {
    const ALLOW_USER_INTERACTION: u32 = 1;
    let authority = AuthorityProxy::new(connection)
        .await
        .map_err(|error| format!("Polkit: {error}"))?;
    let subject = (
        "system-bus-name",
        HashMap::from([("name", Value::from(sender))]),
    );
    let (allowed, _, _) = authority
        .check_authorization(&subject, action, HashMap::new(), ALLOW_USER_INTERACTION, "")
        .await
        .map_err(|error| format!("Polkit: {error}"))?;
    if allowed {
        Ok(())
    } else {
        Err("Not allowed".into())
    }
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;
}

/// logind's block on sleep and shutdown; None without logind.
async fn inhibit(connection: &Connection) -> Option<OwnedFd> {
    let login = LoginProxy::new(connection).await.ok()?;
    login
        .inhibit(
            "sleep:shutdown",
            "Denial packages",
            "Changing packages or boot images",
            "block",
        )
        .await
        .map_err(|error| eprintln!("denial-packages: no sleep inhibitor: {error}"))
        .ok()
}

/// Sends a transaction's progress as signals, at most ten a second for one
/// package.
struct Emitter {
    connection: Connection,
    last: Mutex<(String, String, Instant)>,
}

impl Emitter {
    fn new(connection: Connection) -> Emitter {
        Emitter {
            connection,
            last: Mutex::new((String::new(), String::new(), Instant::now())),
        }
    }

    fn emitter(&self) -> SignalEmitter<'_> {
        SignalEmitter::new(&self.connection, PATH).expect("a valid path")
    }
}

impl Report for Emitter {
    fn progress(&self, stage: &str, package: &str, percent: u32, current: u32, total: u32) {
        {
            let mut last = self.last.lock().expect("not poisoned");
            let same = last.0 == stage && last.1 == package;
            if same && percent < 100 && last.2.elapsed().as_millis() < 100 {
                return;
            }
            *last = (stage.to_owned(), package.to_owned(), Instant::now());
        }
        let emitter = self.emitter();
        let _ = future::block_on(Service::progress(
            &emitter, stage, package, percent, current, total,
        ));
    }

    fn message(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let emitter = self.emitter();
        let _ = future::block_on(Service::message(&emitter, text));
    }
}
