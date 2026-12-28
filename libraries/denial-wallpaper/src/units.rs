//! The user's systemd units, through their manager on the session bus. All of
//! it blocks: call it off the main thread.

use zbus::blocking::Connection;
use zbus::zvariant::{DynamicType, OwnedObjectPath};

const MANAGER: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const INTERFACE: &str = "org.freedesktop.systemd1.Manager";

/// Whether `name` is a service's plain name, the only kind taken from a
/// desktop entry: no path, no option, nothing systemd would read as more
/// than a name.
pub fn is_service(name: &str) -> bool {
    name.strip_suffix(".service").is_some_and(|stem| {
        !stem.is_empty()
            && name.len() < 256
            && !stem.starts_with(['-', '.'])
            && stem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@'))
    })
}

/// Starts `unit` afresh, whether it runs or not. A start that failed before
/// leaves a unit refusing more, so that is forgotten first.
pub fn restart(unit: &str) -> Result<(), String> {
    let bus = bus()?;
    let _ = call(&bus, "ResetFailedUnit", &(unit,));
    call(&bus, "RestartUnit", &(unit, "replace"))
}

pub fn stop(unit: &str) -> Result<(), String> {
    call(&bus()?, "StopUnit", &(unit, "replace"))
}

/// Starts `unit` now and with every session.
pub fn enable(unit: &str) -> Result<(), String> {
    let bus = bus()?;
    call(&bus, "EnableUnitFiles", &(vec![unit], false, true))?;
    call(&bus, "Reload", &())?;
    let _ = call(&bus, "ResetFailedUnit", &(unit,));
    call(&bus, "StartUnit", &(unit, "replace"))
}

/// Stops `unit` and starts it with no session any more.
pub fn disable(unit: &str) -> Result<(), String> {
    let bus = bus()?;
    call(&bus, "DisableUnitFiles", &(vec![unit], false))?;
    call(&bus, "Reload", &())?;
    // One that is not loaded does not run.
    if running_on(&bus, unit) {
        call(&bus, "StopUnit", &(unit, "replace"))?;
    }
    Ok(())
}

/// Starts `start` now and with every session, and stops each of `stop` for
/// good; the first thing that failed, once all of it was tried. Changes are
/// made one after another, and the program ends only when
/// [`working`](crate::working) says no.
pub fn change(start: Option<&str>, stop: &[String]) -> Result<(), String> {
    let _turn = crate::apply::turn();
    let mut outcome = start.map_or(Ok(()), enable);
    for unit in stop {
        outcome = outcome.and(disable(unit));
    }
    outcome
}

/// Whether `unit` runs, or is starting.
pub fn running(unit: &str) -> bool {
    bus().is_ok_and(|bus| running_on(&bus, unit))
}

fn running_on(bus: &Connection, unit: &str) -> bool {
    let state = || -> zbus::Result<String> {
        let path: OwnedObjectPath = bus
            .call_method(Some(MANAGER), PATH, Some(INTERFACE), "GetUnit", &(unit,))?
            .body()
            .deserialize()?;
        zbus::blocking::Proxy::new(bus, MANAGER, path, "org.freedesktop.systemd1.Unit")?
            .get_property("ActiveState")
    };
    state().is_ok_and(|state| matches!(state.as_str(), "active" | "activating" | "reloading"))
}

fn bus() -> Result<Connection, String> {
    Connection::session().map_err(|error| error.to_string())
}

fn call<B: zbus::export::serde::Serialize + DynamicType>(
    bus: &Connection,
    method: &str,
    body: &B,
) -> Result<(), String> {
    bus.call_method(Some(MANAGER), PATH, Some(INTERFACE), method, body)
        .map(drop)
        .map_err(|error| match error {
            zbus::Error::MethodError(_, Some(said), _) => said,
            error => error.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::is_service;

    #[test]
    fn only_a_plain_services_name_is_taken() {
        for name in [
            "upaaod.service",
            "org.denialwm.UpaAOD.service",
            "a@b.service",
        ] {
            assert!(is_service(name), "{name}");
        }
        for name in [
            "",
            ".service",
            "upaaod",
            "upaaod.target",
            "/etc/evil.service",
            "../evil.service",
            "a b.service",
            "--now.service",
            "a.service\nb.service",
            "a.service;b.service",
        ] {
            assert!(!is_service(name), "{name}");
        }
    }
}
