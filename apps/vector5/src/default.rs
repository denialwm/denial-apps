//! Whether links from other apps open here, as the desktop's own list of
//! apps for a kind of file has it.

use std::process::Command;

const OPENS: [&str; 3] = [
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "text/html",
];

fn file() -> String {
    format!("{}.desktop", crate::instance::NAME)
}

pub fn is_default() -> bool {
    Command::new("xdg-mime")
        .args(["query", "default", OPENS[1]])
        .output()
        .is_ok_and(|said| String::from_utf8_lossy(&said.stdout).trim() == file())
}

pub fn make_default() {
    let done = Command::new("xdg-mime")
        .arg("default")
        .arg(file())
        .args(OPENS)
        .status();
    match done {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("vector5: xdg-mime: {status}"),
        Err(error) => eprintln!("vector5: xdg-mime: {error}"),
    }
}
