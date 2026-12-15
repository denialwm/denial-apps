//! Session D-Bus client for Phonewave's UnifiedPush distributor (`org.denialwm.Push1`).

use std::collections::HashMap;

use denial_look::words::{fill, tr};
use zbus::Connection;
use zbus::fdo::DBusProxy;
use zbus::zvariant::{OwnedValue, Value};

const NAME: &str = "org.denialwm.Push";
const PATH: &str = "/org/denialwm/Push";
const INTERFACE: &str = "org.denialwm.Push1";

pub const DEFAULT_NTFY_URL: &str = "https://ntfy.sh";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Registration {
    pub token: String,
    pub service: String,
    pub description: String,
    pub endpoint: String,
    pub created_at: i64,
    pub last_message_at: i64,
    pub message_count: u64,
}

impl Registration {
    pub fn title(&self) -> &str {
        if !self.description.is_empty() {
            &self.description
        } else {
            &self.service
        }
    }

    pub fn subtitle(&self) -> String {
        let mut parts = Vec::new();
        if !self.description.is_empty() && self.description != self.service {
            parts.push(self.service.clone());
        }
        let count_label = match self.message_count {
            0 => tr("No pushes yet").to_owned(),
            1 => tr("1 push").to_owned(),
            n => fill("{count} pushes", &[("count", &n.to_string())]),
        };
        parts.push(count_label);
        parts.join(" · ")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Status {
    pub enabled: bool,
    pub backend: String,
    pub server_url: String,
    pub has_auth_token: bool,
    pub connected: bool,
    pub status: String,
    pub last_error: String,
    pub registrations: Vec<Registration>,
}

fn prop<T: TryFrom<OwnedValue>>(props: &HashMap<String, OwnedValue>, name: &str) -> Option<T> {
    props
        .get(name)
        .and_then(|value| value.try_clone().ok()?.try_into().ok())
}

fn parse_registration(map: HashMap<String, OwnedValue>) -> Option<Registration> {
    let token = prop::<String>(&map, "token")?;
    let service = prop::<String>(&map, "service").unwrap_or_default();
    let description = prop::<String>(&map, "description").unwrap_or_default();
    let endpoint = prop::<String>(&map, "endpoint").unwrap_or_default();
    let created_at = prop::<i64>(&map, "created_at").unwrap_or(0);
    let last_message_at = prop::<i64>(&map, "last_message_at").unwrap_or(0);
    let message_count = prop::<u64>(&map, "message_count").unwrap_or(0);
    Some(Registration {
        token,
        service,
        description,
        endpoint,
        created_at,
        last_message_at,
        message_count,
    })
}

async fn service_available(bus: &Connection) -> bool {
    let Ok(dbus) = DBusProxy::new(bus).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(NAME) else {
        return false;
    };
    if dbus.name_has_owner(name).await.unwrap_or(false) {
        return true;
    }
    dbus.list_activatable_names()
        .await
        .map(|names| names.iter().any(|n| n.as_str() == NAME))
        .unwrap_or(false)
}

/// Reads the UnifiedPush distributor state on the session bus if installed or running.
pub async fn read() -> Option<Status> {
    let bus = Connection::session().await.ok()?;
    if !service_available(&bus).await {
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
    let enabled = prop::<bool>(&props, "Enabled").unwrap_or(false);
    let backend = prop::<String>(&props, "Backend").unwrap_or_else(|| "autopush".into());
    let server_url = prop::<String>(&props, "ServerUrl").unwrap_or_default();
    let has_auth_token = prop::<bool>(&props, "HasAuthToken").unwrap_or(false);
    let connected = prop::<bool>(&props, "Connected").unwrap_or(false);
    let status = prop::<String>(&props, "Status").unwrap_or_default();
    let last_error = prop::<String>(&props, "LastError").unwrap_or_default();
    let mut registrations: Vec<Registration> =
        prop::<Vec<HashMap<String, OwnedValue>>>(&props, "Registrations")
            .unwrap_or_default()
            .into_iter()
            .filter_map(parse_registration)
            .collect();
    registrations.sort_by_cached_key(|r| r.title().to_lowercase());
    Some(Status {
        enabled,
        backend,
        server_url,
        has_auth_token,
        connected,
        status,
        last_error,
        registrations,
    })
}

async fn configure(options: HashMap<&str, Value<'_>>) -> Result<(), String> {
    let bus = Connection::session()
        .await
        .map_err(|e| format!("session bus unavailable: {e}"))?;
    bus.call_method(Some(NAME), PATH, Some(INTERFACE), "Configure", &(options,))
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn set_enabled(enabled: bool) -> Result<(), String> {
    let mut opts = HashMap::new();
    opts.insert("enabled", Value::from(enabled));
    configure(opts).await
}

pub async fn set_backend(backend: &str) -> Result<(), String> {
    let mut opts = HashMap::new();
    opts.insert("backend", Value::from(backend));
    configure(opts).await
}

pub async fn set_server_url(url: &str) -> Result<(), String> {
    let mut opts = HashMap::new();
    opts.insert("server_url", Value::from(url));
    configure(opts).await
}

pub async fn set_auth_token(token: Option<&str>) -> Result<(), String> {
    let mut opts = HashMap::new();
    match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(value) => {
            opts.insert("auth_token", Value::from(value));
        }
        None => {
            opts.insert("clear_auth_token", Value::from(true));
        }
    }
    configure(opts).await
}

pub async fn revoke(token: &str) -> Result<(), String> {
    let bus = Connection::session()
        .await
        .map_err(|e| format!("session bus unavailable: {e}"))?;
    bus.call_method(Some(NAME), PATH, Some(INTERFACE), "Revoke", &(token,))
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn backend_index(status: Option<&Status>) -> usize {
    match status.map(|s| s.backend.as_str()) {
        Some("ntfy") => 1,
        _ => 0,
    }
}

pub fn backend_label(backend: &str) -> &'static str {
    match backend {
        "ntfy" => "ntfy",
        _ => "Mozilla Autopush",
    }
}

pub fn format_status(status: Option<&Status>) -> String {
    let Some(status) = status else {
        return tr("No push service installed").to_owned();
    };
    if !status.enabled {
        return tr("Off").to_owned();
    }
    let state = match status.status.as_str() {
        "connected" => tr("Connected"),
        "connecting" => tr("Connecting"),
        "reconnecting" => tr("Reconnecting"),
        "error" => tr("Connection failed"),
        "disabled" => tr("Off"),
        _ => tr("Idle"),
    };
    let mut parts = vec![state.to_owned(), backend_label(&status.backend).to_owned()];
    if !status.last_error.is_empty() && matches!(status.status.as_str(), "reconnecting" | "error") {
        parts.push(status.last_error.clone());
    }
    parts.join(" · ")
}

pub fn format_apps_count(status: Option<&Status>) -> String {
    match status.map(|s| s.registrations.len()) {
        None | Some(0) => tr("None").to_owned(),
        Some(1) => tr("1 app").to_owned(),
        Some(count) => fill("{count} apps", &[("count", &count.to_string())]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_status_and_app_counts() {
        assert_eq!(format_status(None), "No push service installed");
        assert_eq!(format_apps_count(None), "None");

        let mut st = Status {
            enabled: true,
            backend: "autopush".into(),
            server_url: "wss://push.services.mozilla.com/".into(),
            has_auth_token: false,
            connected: true,
            status: "connected".into(),
            last_error: String::new(),
            registrations: vec![Registration {
                token: "t1".into(),
                service: "org.kde.neochat".into(),
                description: "NeoChat".into(),
                endpoint: "https://example.test/1".into(),
                created_at: 100,
                last_message_at: 0,
                message_count: 2,
            }],
        };
        assert_eq!(format_status(Some(&st)), "Connected · Mozilla Autopush");
        assert_eq!(format_apps_count(Some(&st)), "1 app");
        assert_eq!(backend_index(Some(&st)), 0);
        assert_eq!(st.registrations[0].subtitle(), "org.kde.neochat · 2 pushes");

        st.backend = "ntfy".into();
        st.status = "reconnecting".into();
        st.last_error = "Network offline".into();
        assert_eq!(
            format_status(Some(&st)),
            "Reconnecting · ntfy · Network offline"
        );
        assert_eq!(backend_index(Some(&st)), 1);

        st.enabled = false;
        assert_eq!(format_status(Some(&st)), "Off");
    }
}
