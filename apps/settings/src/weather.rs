//! Live status of the session D-Bus weather provider (`org.denialwm.Weather1`).
//!
//! Settings never activates the provider itself: it inspects the service only
//! when a provider already owns `org.denialwm.Weather` on the session bus.

use std::collections::HashMap;

use denial_look::words::tr;
use zbus::Connection;
use zbus::fdo::DBusProxy;
use zbus::zvariant::OwnedValue;

const NAME: &str = "org.denialwm.Weather";
const PATH: &str = "/org/denialwm/Weather";
const INTERFACE: &str = "org.denialwm.Weather1";

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub available: bool,
    pub temperature_c: Option<f64>,
    pub location: String,
    pub provider_name: String,
}

fn prop<T: TryFrom<OwnedValue>>(props: &HashMap<String, OwnedValue>, name: &str) -> Option<T> {
    props
        .get(name)
        .and_then(|value| value.try_clone().ok()?.try_into().ok())
}

/// Reads the active weather provider on the session bus without activating one.
pub async fn read() -> Option<Status> {
    let bus = Connection::session().await.ok()?;
    let dbus = DBusProxy::new(&bus).await.ok()?;
    let name = zbus::names::BusName::try_from(NAME).ok()?;
    if !dbus.name_has_owner(name).await.unwrap_or(false) {
        return None;
    }
    let reply = bus
        .call_method(
            Some(NAME),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(INTERFACE,),
        )
        .await
        .ok()?;
    let props: HashMap<String, OwnedValue> = reply.body().deserialize().ok()?;
    let available = prop::<bool>(&props, "Available").unwrap_or(false);
    let temperature_c = prop::<f64>(&props, "TemperatureC").filter(|v| v.is_finite());
    let location = prop::<String>(&props, "Location")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let provider_name = prop::<String>(&props, "ProviderName")
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(Status {
        available: available && temperature_c.is_some(),
        temperature_c,
        location,
        provider_name,
    })
}

/// Human-readable summary for the Provider row on Date and time.
pub fn format_status(status: Option<&Status>, fahrenheit: bool) -> String {
    let Some(status) = status else {
        return tr("No weather provider running").to_owned();
    };
    let mut parts = Vec::new();
    if !status.provider_name.is_empty() {
        parts.push(status.provider_name.clone());
    }
    if status.available
        && let Some(c) = status.temperature_c
    {
        let (value, symbol) = if fahrenheit {
            (((c * 9.0 / 5.0) + 32.0).round() as i64, "°F")
        } else {
            (c.round() as i64, "°C")
        };
        parts.push(format!("{value} {symbol}"));
        if !status.location.is_empty() {
            parts.push(status.location.clone());
        }
    } else {
        parts.push(tr("Waiting for data").to_owned());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_provider_status() {
        assert_eq!(format_status(None, false), "No weather provider running");
        let ready = Status {
            available: true,
            temperature_c: Some(20.4),
            location: "Rome".into(),
            provider_name: "Open-Meteo".into(),
        };
        assert_eq!(
            format_status(Some(&ready), false),
            "Open-Meteo · 20 °C · Rome"
        );
        assert_eq!(
            format_status(Some(&ready), true),
            "Open-Meteo · 69 °F · Rome"
        );

        let pending = Status {
            available: false,
            temperature_c: None,
            location: String::new(),
            provider_name: "Open-Meteo".into(),
        };
        assert_eq!(
            format_status(Some(&pending), false),
            "Open-Meteo · Waiting for data"
        );
    }
}
