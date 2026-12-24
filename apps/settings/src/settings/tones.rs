//! The tone pickers of the Sound page: the default and silence, Denial's
//! tones, then the person's own, which they add from a file and remove. A
//! tap picks a tone and plays it; another stops it, as leaving the screen
//! or the window does.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::words::fill;
use denial_look_gpui::{Icon, Item, Segment, say};
use gpui::{Context, SharedString, Stateful, Task, prelude::*};
use serde_json::{Value, json};

use super::{Dialog, Screen, Settings};
use crate::denial;
use crate::tones::{self, Kind, Picked, Sound, Standard};

/// How often a tone that plays is asked whether it has ended.
const LISTEN: Duration = Duration::from_millis(200);

/// The tones as Settings knows them.
#[derive(Default)]
pub(in crate::settings) struct Tones {
    /// What each kind's row on the Sound page says.
    shown: [SharedString; 4],
    /// The picker's kind, and what is picked in it.
    kind: Option<Kind>,
    picked: Picked,
    /// The picker's rows, once its folders are read.
    rows: Vec<Row>,
    reading: Option<Task<()>>,
    playing: Option<Playing>,
}

/// A tone being tried, until it ends or has played long enough.
struct Playing {
    file: PathBuf,
    sound: Sound,
    _until: Task<()>,
}

/// One row of a picker, and where it sits in its island.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// The name of the island under it.
    Title(&'static str),
    Default {
        name: SharedString,
        file: Option<PathBuf>,
        segment: Segment,
    },
    None {
        segment: Segment,
    },
    Tone {
        name: SharedString,
        file: PathBuf,
        own: bool,
        segment: Segment,
    },
    Add {
        segment: Segment,
    },
}

/// What the default is called.
fn default_name(standard: &Standard) -> SharedString {
    match standard {
        Standard::Tone(file) => fill("Default ({tone})", &[("tone", &tones::name(file))]).into(),
        Standard::BuiltIn => say("Default"),
        Standard::Silent => say("Default (no sound)"),
    }
}

/// The rows of a picker whose default is `standard`.
fn rows(standard: &Standard, theirs: Vec<PathBuf>, own: Vec<PathBuf>) -> Vec<Row> {
    let mut rows = vec![
        Row::Default {
            name: default_name(standard),
            file: match standard {
                Standard::Tone(file) => Some(file.clone()),
                Standard::BuiltIn | Standard::Silent => None,
            },
            segment: Segment::at(0, 2),
        },
        Row::None {
            segment: Segment::at(1, 2),
        },
    ];
    let island = |files: Vec<PathBuf>, own: bool, count: usize| {
        files
            .into_iter()
            .enumerate()
            .map(move |(ix, file)| Row::Tone {
                name: tones::name(&file).into(),
                file,
                own,
                segment: Segment::at(ix, count),
            })
    };
    if !theirs.is_empty() {
        let count = theirs.len();
        rows.push(Row::Title("Denial's tones"));
        rows.extend(island(theirs, false, count));
    }
    let count = own.len() + 1;
    rows.push(Row::Title("Your tones"));
    rows.extend(island(own, true, count));
    rows.push(Row::Add {
        segment: Segment::at(count - 1, count),
    });
    rows
}

impl Settings {
    /// What the row of `kind` says under its title.
    pub(super) fn tone_shown(&self, kind: Kind) -> SharedString {
        self.tones.shown[kind as usize].clone()
    }

    /// The kind whose picker shows.
    fn tone_kind(&self) -> Option<Kind> {
        match self.screen {
            Screen::Tones(kind) => Some(kind),
            _ => None,
        }
    }

    /// Works out what the rows and the picker say, from Denial's settings:
    /// when the Sound page or a picker opens, and as those change. A tone
    /// that plays stops with its picker.
    pub(super) fn follow_tones(&mut self, cx: &mut Context<Self>) {
        let kind = self.tone_kind();
        if kind.is_none() || kind != self.tones.kind {
            self.tones.playing = None;
            self.tones.reading = None;
        }
        if kind.is_none() && !self.screen.is_page("sound") {
            self.tones.kind = None;
            return;
        }
        let document = self.denial.document.as_ref().unwrap_or(&Value::Null);
        for each in Kind::ALL {
            let shown = match Picked::of(document, each) {
                Picked::Default => default_name(&tones::standard(each, denial_wallpaper::mobile())),
                Picked::None => say("None"),
                Picked::File(file) => tones::name(&file).into(),
            };
            self.tones.shown[each as usize] = shown;
        }
        let Some(kind) = kind else {
            self.tones.kind = None;
            return;
        };
        self.tones.picked = Picked::of(document, kind);
        if self.tones.kind != Some(kind) {
            self.tones.kind = Some(kind);
            self.tones.rows.clear();
            self.read_tones(kind, cx);
        }
    }

    /// Reads the folders of `kind` into the picker's rows.
    fn read_tones(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.tones.reading = Some(cx.spawn(async move |this, cx| {
            let rows = cx
                .background_spawn(async move {
                    let (theirs, own) = tones::list(kind);
                    rows(
                        &tones::standard(kind, denial_wallpaper::mobile()),
                        theirs,
                        own,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.tones.reading = None;
                if view.tones.kind == Some(kind) && view.tones.rows != rows {
                    view.tones.rows = rows;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn tones_len(&self) -> usize {
        self.tones.rows.len()
    }

    /// Row `ix` of the picker of `kind`.
    pub(super) fn tones_item(
        &self,
        kind: Kind,
        ix: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Item {
        // The picker that leaves has given its rows to the next.
        let Some(row) = self.tones.rows.get(ix) else {
            return Item::None;
        };
        let ends = |segment: &Segment| (segment.first, segment.last);
        match row {
            Row::Title(title) => Item::apart(self.chip_row(*title)),
            Row::Default {
                name,
                file,
                segment,
            } => {
                let picked = self.tones.picked == Picked::Default;
                let row = self.row("tone-default", None, name.clone(), None, ends(segment));
                Item::row(
                    *segment,
                    Some(0.0),
                    self.tone_row(row, kind, Picked::Default, file.clone(), picked, live, cx),
                )
            }
            Row::None { segment } => {
                let picked = self.tones.picked == Picked::None;
                let row = self.row("tone-none", None, "None", None, ends(segment));
                Item::row(
                    *segment,
                    Some(0.0),
                    self.tone_row(row, kind, Picked::None, None, picked, live, cx),
                )
            }
            Row::Tone {
                name,
                file,
                own,
                segment,
            } => {
                let tone = Picked::File(file.clone());
                let picked = self.tones.picked == tone;
                let id = SharedString::from(file.to_string_lossy().into_owned());
                let row = self.row(id, None, name.clone(), None, ends(segment));
                let mut row = self.tone_row(row, kind, tone, Some(file.clone()), picked, live, cx);
                if *own {
                    let file = file.clone();
                    // The button is as high as a row without it.
                    row = row.py(gpui::px(0.)).pr(gpui::px(6.)).child(self.icon_button(
                        "tone-remove",
                        Icon::Delete,
                        live,
                        cx,
                        move |this, _, cx| this.ask_remove_tone(file.clone(), cx),
                    ));
                }
                Item::row(*segment, Some(0.0), row)
            }
            Row::Add { segment } => {
                let row = self.row(
                    "tone-add",
                    Some(Icon::Plus),
                    "Add a file",
                    Some("WAV, FLAC, OGG, Opus or MP3".into()),
                    ends(segment),
                );
                Item::row(
                    *segment,
                    Some(0.0),
                    self.live(row, live, cx, move |this, _, cx| this.add_tone(kind, cx)),
                )
            }
        }
    }

    /// `row` with its mark and its tap: it picks `tone` and plays `file`.
    #[expect(clippy::too_many_arguments)]
    fn tone_row(
        &self,
        row: Stateful<gpui::Div>,
        kind: Kind,
        tone: Picked,
        file: Option<PathBuf>,
        picked: bool,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        // The default and its tone in the list are one file: the picked row
        // says it plays.
        let plays = picked && file.is_some() && self.tone_playing() == file.as_deref();
        let row = row
            .when(plays, |row| row.child(self.value("Playing")))
            .child(self.radio(picked));
        self.live(row, live, cx, move |this, _, cx| {
            this.pick_tone(kind, tone.clone(), file.clone(), cx)
        })
    }

    fn tone_playing(&self) -> Option<&Path> {
        self.tones
            .playing
            .as_ref()
            .map(|playing| playing.file.as_path())
    }

    /// Picks `tone` and plays `file`; the picked one that plays stops.
    fn pick_tone(
        &mut self,
        kind: Kind,
        tone: Picked,
        file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let again = self.tones.picked == tone;
        if again && self.tones.playing.is_some() {
            return self.stop_tone(cx);
        }
        if !again {
            self.set_tone(kind, tone, cx);
        }
        self.tones.playing = None;
        // Denial that does not answer keeps nothing: nothing plays as if.
        if let Some(file) = file.filter(|_| self.denial.document.is_some()) {
            self.play_tone(kind, file, cx);
        }
    }

    /// Keeps `tone` for `kind`.
    fn set_tone(&mut self, kind: Kind, tone: Picked, cx: &mut Context<Self>) {
        let kept = tone.kept();
        self.change(
            kind.title(),
            move |document| denial::put(document, kind.path(), json!(kept)),
            cx,
        );
        self.follow_tones(cx);
    }

    fn play_tone(&mut self, kind: Kind, file: PathBuf, cx: &mut Context<Self>) {
        let document = self.denial.document.as_ref().unwrap_or(&Value::Null);
        let sound = match Sound::play(&file, kind.volume(document)) {
            Ok(sound) => sound,
            Err(error) => {
                eprintln!("settings: playing {}: {error}", file.display());
                return self.note("Could not play the sound", cx);
            }
        };
        let end = Instant::now() + kind.longest();
        let until = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LISTEN).await;
                let over = this.update(cx, |view, cx| {
                    let over = Instant::now() >= end
                        || view
                            .tones
                            .playing
                            .as_mut()
                            .is_none_or(|playing| playing.sound.ended());
                    if over {
                        view.stop_tone(cx);
                    }
                    over
                });
                if over.unwrap_or(true) {
                    return;
                }
            }
        });
        self.tones.playing = Some(Playing {
            file,
            sound,
            _until: until,
        });
        cx.notify();
    }

    /// Stops the tone that plays.
    pub(super) fn stop_tone(&mut self, cx: &mut Context<Self>) {
        if self.tones.playing.take().is_some() {
            cx.notify();
        }
    }

    /// Copies a file the person chooses among their tones, and picks it.
    fn add_tone(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.stop_tone(cx);
        self.choose_file("Choose a sound", cx, move |this, file, cx| {
            if !tones::is_tone(&file) {
                return this.note("Choose a WAV, FLAC, OGG, Opus or MP3 file", cx);
            }
            cx.spawn(async move |this, cx| {
                let added = cx
                    .background_spawn(async move { tones::add(kind, &file) })
                    .await;
                let _ = this.update(cx, |view, cx| match added {
                    Ok(file) => {
                        view.set_tone(kind, Picked::File(file), cx);
                        if view.tones.kind == Some(kind) {
                            view.read_tones(kind, cx);
                        }
                    }
                    Err(error) => view.note(
                        fill(
                            "Could not add the sound: {why}",
                            &[("why", &error.to_string())],
                        ),
                        cx,
                    ),
                });
            })
            .detach();
        });
    }

    fn ask_remove_tone(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        self.stop_tone(cx);
        self.show(
            Dialog::Confirm {
                title: fill("Remove {tone}?", &[("tone", &tones::name(&file))]).into(),
                consequence: "The file is deleted. What used this sound goes back to the default"
                    .into(),
                action: "Remove",
                confirm: Rc::new(move |this, _, cx| this.remove_tone(file.clone(), cx)),
            },
            cx,
        );
    }

    /// Removes a tone of the person's own; every kind that had it goes back
    /// to its default first.
    fn remove_tone(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let gone = Picked::File(file.clone());
        let document = self.denial.document.as_ref().unwrap_or(&Value::Null);
        let used: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| Picked::of(document, *kind) == gone)
            .collect();
        if !used.is_empty() {
            self.change(
                "Sound",
                move |document| {
                    for kind in &used {
                        denial::put(document, kind.path(), json!(""));
                    }
                },
                cx,
            );
            self.follow_tones(cx);
        }
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_spawn(async move { tones::remove(&file) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Err(error) = removed {
                    view.note(
                        fill(
                            "Could not remove the sound: {why}",
                            &[("why", &error.to_string())],
                        ),
                        cx,
                    );
                }
                if let Some(kind) = view.tones.kind {
                    view.read_tones(kind, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_picker_without_denials_tones_has_the_rest() {
        let rows = rows(&Standard::BuiltIn, Vec::new(), Vec::new());
        assert!(matches!(rows[0], Row::Default { file: None, .. }));
        assert!(matches!(rows[1], Row::None { .. }));
        assert_eq!(rows[2], Row::Title("Your tones"));
        assert_eq!(
            rows[3..],
            [Row::Add {
                segment: Segment::ALONE
            }]
        );
    }

    #[test]
    fn denials_tones_come_before_the_persons() {
        let rows = rows(
            &Standard::Tone("/d/Denial.wav".into()),
            files(&["/d/Denial.wav", "/d/Glass.wav"]),
            files(&["/o/Mine.mp3"]),
        );
        let names: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                Row::Title(title) => title,
                Row::Default { .. } => "default",
                Row::None { .. } => "none",
                Row::Tone { name, .. } => name.as_ref(),
                Row::Add { .. } => "add",
            })
            .collect();
        assert_eq!(
            names,
            [
                "default",
                "none",
                "Denial's tones",
                "Denial",
                "Glass",
                "Your tones",
                "Mine",
                "add"
            ]
        );
        assert!(matches!(&rows[6], Row::Tone { own: true, segment, .. }
            if *segment == Segment::at(0, 2)));
    }
}
