//! Packages' line to the `denial-packages` service on the system bus, or
//! on the session bus with `DENIAL_PACKAGES_BUS=session`, where
//! `denial-packages --session` searches and plans for development.

use std::time::Duration;

use denial_packages::Packages1Proxy;
use futures_lite::{FutureExt, Stream, StreamExt};

/// What the service tells while Packages runs.
pub enum Event {
    Progress {
        stage: String,
        package: String,
        percent: u32,
        current: u32,
        total: u32,
    },
    Message(String),
    Finished {
        ok: bool,
        text: String,
        changed: Vec<String>,
    },
    Busy(bool),
}

/// How long Apply may wait for the sign-in dialog.
pub const SIGN_IN: Duration = Duration::from_secs(5 * 60);

pub async fn connect() -> zbus::Result<Packages1Proxy<'static>> {
    let bus = if std::env::var("DENIAL_PACKAGES_BUS").is_ok_and(|bus| bus == "session") {
        zbus::Connection::session().await?
    } else {
        zbus::Connection::system().await?
    };
    Packages1Proxy::new(&bus).await
}

/// Everything the service tells, as one stream.
pub async fn events(
    proxy: &Packages1Proxy<'static>,
) -> zbus::Result<impl Stream<Item = Event> + use<>> {
    let progress = proxy.receive_progress().await?.filter_map(|signal| {
        let args = signal.args().ok()?;
        Some(Event::Progress {
            stage: args.stage,
            package: args.package,
            percent: args.percent,
            current: args.current,
            total: args.total,
        })
    });
    let messages = proxy
        .receive_message()
        .await?
        .filter_map(|signal| Some(Event::Message(signal.args().ok()?.text)));
    let finished = proxy.receive_finished().await?.filter_map(|signal| {
        let args = signal.args().ok()?;
        Some(Event::Finished {
            ok: args.ok,
            text: args.text,
            changed: args.changed,
        })
    });
    let busy = proxy
        .receive_busy_changed()
        .await
        .then(|change| async move { Event::Busy(change.get().await.unwrap_or_default()) });
    Ok(progress.or(messages).or(finished).or(busy))
}

/// Apply, given as long as the sign-in dialog may stay open.
pub async fn apply(
    proxy: &Packages1Proxy<'static>,
    kind: &str,
    names: &[String],
    plan: &denial_packages::Plan,
) -> zbus::Result<()> {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    signed_in(proxy.apply(kind, &names, plan)).await
}

/// A call that answers once Polkit allowed it, given as long as the
/// sign-in dialog may stay open.
async fn signed_in(call: impl Future<Output = zbus::Result<()>>) -> zbus::Result<()> {
    call.or(async {
        async_io::Timer::after(SIGN_IN).await;
        Err(zbus::Error::InputOutput(
            std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
        ))
    })
    .await
}

/// Writes `release` of the boot list to `part`, as Apply runs a change.
pub async fn boot_flash(
    proxy: &Packages1Proxy<'static>,
    part: &str,
    release: &str,
) -> zbus::Result<()> {
    signed_in(proxy.boot_flash(part, release)).await
}

/// Writes back what the last update of `part` replaced.
pub async fn boot_restore(proxy: &Packages1Proxy<'static>, part: &str) -> zbus::Result<()> {
    signed_in(proxy.boot_restore(part)).await
}

/// Restarts the phone through logind, which asks for a password only where
/// its policy wants one.
pub async fn restart() -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    bus.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        Some("org.freedesktop.login1.Manager"),
        "Reboot",
        &(true,),
    )
    .await?;
    Ok(())
}

/// What a failed call says, for the user.
pub fn said(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(text), _) => text.clone(),
        zbus::Error::FDO(error) => match error.as_ref() {
            zbus::fdo::Error::Failed(text) | zbus::fdo::Error::AccessDenied(text) => text.clone(),
            other => other.to_string(),
        },
        other => other.to_string(),
    }
}

/// Whether Polkit refused the change, or its dialog was closed.
pub fn refused(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::MethodError(name, ..) => name.as_str().ends_with(".AccessDenied"),
        zbus::Error::FDO(error) => matches!(error.as_ref(), zbus::fdo::Error::AccessDenied(_)),
        _ => false,
    }
}

/// Whether the service is not there to answer.
pub fn missing(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::MethodError(name, ..) => {
            let name = name.as_str();
            name.ends_with(".ServiceUnknown") || name.ends_with(".NameHasNoOwner")
        }
        zbus::Error::FDO(error) => matches!(
            error.as_ref(),
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
        ),
        _ => false,
    }
}
