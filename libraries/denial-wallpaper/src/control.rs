//! Denial's settings document, through deniald's control socket (Denial's
//! docs/protocol/control-v1.md). It blocks: call it off the main thread.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

/// How long Denial may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

const SILENT: &str = "Denial does not answer";

fn call(method: &str, params: Option<Value>) -> Result<Value, String> {
    let socket = std::env::var_os("DENIAL_SOCKET").map_or_else(
        || {
            PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default())
                .join("denial/control.sock")
        },
        PathBuf::from,
    );
    let ask = || -> std::io::Result<Value> {
        let mut connection = UnixStream::connect(&socket)?;
        connection.set_read_timeout(Some(PATIENCE))?;
        connection.set_write_timeout(Some(PATIENCE))?;
        let mut request = json!({"version": 1, "id": 1, "method": method});
        if let Some(params) = params {
            request["params"] = params;
        }
        let mut line = serde_json::to_vec(&request)?;
        line.push(b'\n');
        connection.write_all(&line)?;
        let mut answer = String::new();
        BufReader::new(connection).read_line(&mut answer)?;
        Ok(serde_json::from_str(&answer)?)
    };
    let mut answer = ask().map_err(|error| {
        eprintln!("wallpaper: {method}: {error}");
        SILENT.to_owned()
    })?;
    if answer["ok"] == true {
        Ok(answer["result"].take())
    } else {
        Err(answer["error"]["code"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned())
    }
}

fn read() -> Result<(Value, Value), String> {
    let mut read = call("settings.document.get", None)?;
    let document = read["document"]
        .as_str()
        .and_then(|document| serde_json::from_str(document).ok())
        .ok_or(SILENT)?;
    Ok((read["revision"].take(), document))
}

/// Denial's settings document.
pub fn document() -> Result<Value, String> {
    read().map(|(_, document)| document)
}

/// Changes the document with `edit`, again on a fresh copy when another
/// change got there first.
pub fn edit(edit: impl Fn(&mut Value)) -> Result<(), String> {
    let mut tries = 3;
    loop {
        let (revision, mut document) = read()?;
        edit(&mut document);
        let applied = call(
            "settings.document.apply",
            Some(json!({
                "expected_revision": revision,
                "document": document.to_string(),
            })),
        );
        tries -= 1;
        match applied {
            Err(code) if code == "conflict" && tries > 0 => continue,
            applied => return applied.map(drop),
        }
    }
}
