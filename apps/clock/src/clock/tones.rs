//! The tone picker, a sheet over the alarm editor: silence, Denial's alarms,
//! the person's own, and a file to add to them. A tap chooses a tone and
//! plays it for a few seconds.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use denial_clock::audio::PREVIEW;
use denial_clock::model::{AlarmTone, BuiltInTone};
use denial_clock::tones::{INSTALLED, add, in_folder, own_folder};
use denial_look::mobile::GESTURE_INSET;
use denial_look::words::{tr, translate};
use denial_look::{Look, motion as look_motion};
use denial_look_gpui::motion::{self, Reveal};
use denial_look_gpui::{
    Icon, Item, Segment, icon, island_list, keep_count, list_state, modal_island, modal_layer,
    modal_sheet, solid,
};
use gpui::{
    AnyElement, Context, Div, EventEmitter, FontWeight, ListOffset, ListState, PathPromptOptions,
    SharedString, Stateful, Task, Window, div, prelude::*, px,
};

use super::parts::{ButtonTone, Glyph, hoverable, icon_button, secondary};
use crate::haptics::Haptics;

/// How far in a row's text starts.
const TEXT_INSET: f32 = 48.0;

pub enum ToneEvent {
    Chosen(AlarmTone),
    Preview(AlarmTone),
    StopPreview,
}

struct Row {
    tone: AlarmTone,
    label: SharedString,
}

/// One item of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    /// A row by its index, and where it sits in its island.
    Tone(usize, Segment),
    OwnHeading,
    Add,
}

pub struct TonePicker {
    look: Rc<Look>,
    pub wide: bool,
    haptics: Haptics,
    reveal: Reveal,
    selected: AlarmTone,
    /// The tones that are not the person's own, then theirs.
    rows: Vec<Row>,
    lines: Vec<Line>,
    list: ListState,
    /// Waits for the preview playing to end.
    previewing: Option<Task<()>>,
    /// Why the last file was not added.
    refused: Option<&'static str>,
    adding: bool,
}

impl EventEmitter<ToneEvent> for TonePicker {}

/// What a tone is called on screen. A file of the person's keeps its name.
pub(super) fn tone_label(tone: &AlarmTone) -> SharedString {
    let own = match tone {
        AlarmTone::File(path) => !Path::new(path).starts_with(INSTALLED),
        AlarmTone::BuiltIn(_) | AlarmTone::Silent => false,
    };
    match translate(tone.label()) {
        Some(word) if !own => word.into(),
        _ => tone.label().to_owned().into(),
    }
}

/// Denial's tones with silence first, then the person's own. `selected` is
/// among them even if it lies elsewhere, as long as it is there.
fn scan(selected: &AlarmTone) -> (Vec<AlarmTone>, Vec<AlarmTone>) {
    let mut denial = vec![AlarmTone::Silent];
    denial.extend(BuiltInTone::ALL.map(AlarmTone::BuiltIn));
    let installed = in_folder(Path::new(INSTALLED));
    denial.extend(
        installed
            .into_iter()
            .filter(|tone| matches!(tone, AlarmTone::File(_))),
    );
    let mut own = own_folder().map_or_else(Vec::new, |folder| in_folder(&folder));
    if let AlarmTone::File(path) = selected
        && !denial.contains(selected)
        && !own.contains(selected)
        && Path::new(path).is_file()
    {
        own.push(selected.clone());
    }
    (denial, own)
}

/// The items for `denial` tones of Denial's and `own` of the person's.
fn lines(denial: usize, own: usize) -> Vec<Line> {
    let mut lines: Vec<Line> = (0..denial)
        .map(|ix| Line::Tone(ix, Segment::at(ix, denial)))
        .collect();
    lines.push(Line::OwnHeading);
    // The row that adds a file ends the island of the person's own.
    lines.extend((0..own).map(|ix| Line::Tone(denial + ix, Segment::at(ix, own + 1))));
    lines.push(Line::Add);
    lines
}

impl TonePicker {
    pub fn new(look: Rc<Look>, haptics: Haptics) -> Self {
        Self {
            look,
            wide: false,
            haptics,
            reveal: Reveal::hidden(),
            selected: AlarmTone::default(),
            rows: Vec::new(),
            lines: Vec::new(),
            list: list_state(0),
            previewing: None,
            refused: None,
            adding: false,
        }
    }

    pub fn restyle(&mut self, look: Rc<Look>, cx: &mut Context<Self>) {
        self.look = look;
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.reveal.is_shown()
    }

    pub fn open(&mut self, selected: AlarmTone, cx: &mut Context<Self>) {
        self.selected = selected;
        self.refused = None;
        self.reveal.set(true, &self.look);
        // What needs no folder is there at once.
        let denial = std::iter::once(AlarmTone::Silent)
            .chain(BuiltInTone::ALL.map(AlarmTone::BuiltIn))
            .collect();
        self.list.reset(0);
        self.show(denial, Vec::new());
        self.refresh(true, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.reveal.is_shown() {
            self.reveal.set(false, &self.look);
            self.stop_preview(cx);
            cx.notify();
        }
    }

    fn show(&mut self, denial: Vec<AlarmTone>, own: Vec<AlarmTone>) {
        self.lines = lines(denial.len(), own.len());
        self.rows = denial
            .into_iter()
            .chain(own)
            .map(|tone| Row {
                label: tone_label(&tone),
                tone,
            })
            .collect();
        keep_count(&self.list, self.lines.len());
    }

    /// Reads the folders again. `reveal` brings the chosen tone on screen.
    fn refresh(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let selected = self.selected.clone();
        cx.spawn(async move |this, cx| {
            let (denial, own) = cx.background_spawn(async move { scan(&selected) }).await;
            let _ = this.update(cx, |view, cx| {
                view.show(denial, own);
                let chosen = view.lines.iter().position(|line| match line {
                    Line::Tone(ix, _) => view.rows[*ix].tone == view.selected,
                    _ => false,
                });
                // The first rows are on screen as it is.
                if let Some(line) = chosen.filter(|line| reveal && *line > 5) {
                    view.list.scroll_to(ListOffset {
                        item_ix: line - 3,
                        offset_in_item: px(0.),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Chooses `tone` and plays it; the one playing already is stopped.
    fn choose(&mut self, tone: AlarmTone, cx: &mut Context<Self>) {
        self.haptics.tick();
        self.refused = None;
        if self.selected == tone && self.previewing.is_some() {
            self.stop_preview(cx);
            cx.notify();
            return;
        }
        self.selected = tone.clone();
        cx.emit(ToneEvent::Chosen(tone.clone()));
        if tone == AlarmTone::Silent {
            self.stop_preview(cx);
        } else {
            cx.emit(ToneEvent::Preview(tone));
            self.previewing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PREVIEW).await;
                let _ = this.update(cx, |view, cx| {
                    view.previewing = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn stop_preview(&mut self, cx: &mut Context<Self>) {
        if self.previewing.take().is_some() {
            cx.emit(ToneEvent::StopPreview);
        }
    }

    /// Opens the system's file picker and copies the file chosen there into
    /// the person's own alarms.
    fn add_file(&mut self, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        self.haptics.tick();
        self.stop_preview(cx);
        self.adding = true;
        self.refused = None;
        cx.notify();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Add").into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen: Result<Option<PathBuf>, &'static str> = match prompt.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Ok(None)) => Ok(None),
                _ => Err("Could not open the file picker"),
            };
            let added = match (chosen, own_folder()) {
                (Err(why), _) => Err(why),
                (Ok(None), _) => Ok(None),
                (Ok(Some(_)), None) => Err("This file cannot be used as a sound"),
                (Ok(Some(path)), Some(folder)) => {
                    cx.background_spawn(async move {
                        add(&path, &folder).map(Some).map_err(|error| {
                            eprintln!("clock: adding {}: {error}", path.display());
                            "This file cannot be used as a sound"
                        })
                    })
                    .await
                }
            };
            let _ = this.update(cx, |view, cx| {
                view.adding = false;
                match added {
                    Ok(None) => {}
                    Ok(Some(tone)) => {
                        // The sheet may have been closed meanwhile; the file
                        // is there for the next time.
                        if view.is_open() {
                            view.choose(tone, cx);
                            view.refresh(true, cx);
                        }
                    }
                    Err(why) => view.refused = Some(tr(why)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn line(&self, ix: usize, cx: &mut Context<Self>) -> Item {
        match self.lines.get(ix) {
            Some(Line::Tone(row, segment)) => self.tone_row(*row, *segment, cx),
            Some(Line::OwnHeading) => Item::apart(
                div()
                    .px(px(14.))
                    .pt(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(secondary(&self.look))
                    .child(tr("Your sounds")),
            ),
            Some(Line::Add) => self.add_row(cx),
            None => Item::None,
        }
    }

    fn tone_row(&self, ix: usize, segment: Segment, cx: &mut Context<Self>) -> Item {
        let Some(row) = self.rows.get(ix) else {
            return Item::None;
        };
        let look = &self.look;
        let selected = row.tone == self.selected;
        let playing = (selected && self.previewing.is_some())
            .then(|| icon(Icon::Speaker, px(18.), solid(look.accent_text)));
        let content = self
            .row(("tone", ix), self.radio(selected), row.label.clone(), None)
            .children(playing)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(tone) = this.rows.get(ix).map(|row| row.tone.clone()) {
                    this.choose(tone, cx);
                }
            }));
        Item::row(segment, Some(TEXT_INSET), content)
    }

    fn add_row(&self, cx: &mut Context<Self>) -> Item {
        let look = &self.look;
        let plus = icon(Icon::Plus, px(20.), solid(look.accent_text)).into_any_element();
        let content = self
            .row(
                "tone-add",
                plus,
                tr("Add a sound file").into(),
                self.refused,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.add_file(cx);
            }));
        let first = !matches!(self.lines.iter().rev().nth(1), Some(Line::Tone(..)));
        let segment = Segment { first, last: true };
        Item::row(segment, Some(TEXT_INSET), content)
    }

    fn row(
        &self,
        id: impl Into<gpui::ElementId>,
        lead: AnyElement,
        label: SharedString,
        note: Option<&'static str>,
    ) -> Stateful<Div> {
        let look = &self.look;
        let element = div()
            .id(id)
            .min_h(px(if self.wide { 44. } else { 52. }))
            .px(px(14.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(solid(look.palette.foreground))
                            .child(label),
                    )
                    .children(note.map(|note| {
                        div()
                            .text_size(px(12.))
                            .text_color(secondary(look))
                            .child(note)
                    })),
            );
        hoverable(element, look, self.wide)
    }

    fn radio(&self, on: bool) -> AnyElement {
        let look = &self.look;
        let ring = if on {
            solid(look.accent)
        } else {
            secondary(look)
        };
        div()
            .flex_none()
            .size(px(20.))
            .rounded_full()
            .border(px(2.))
            .border_color(ring)
            .flex()
            .items_center()
            .justify_center()
            .children(on.then(|| div().size(px(10.)).rounded_full().bg(ring)))
            .into_any_element()
    }

    fn sheet(&self, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let look = self.look.clone();
        let progress = self.reveal.progress(now);
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(18.))
            .pt(px(16.))
            .pb(px(10.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(tr("Sound")),
            )
            .child(icon_button(
                "tones-close",
                &look,
                Glyph::Std(Icon::Close),
                ButtonTone::Clear,
                true,
                self.wide,
                cx,
                |this, _, cx| this.close(cx),
            ));
        let bottom = if self.wide {
            16.0
        } else {
            GESTURE_INSET + 12.0
        };
        let list = div().flex_1().min_h_0().child(island_list(
            &self.list,
            &look,
            4.0,
            bottom,
            cx,
            |view, ix, _, cx| view.line(ix, cx),
        ));
        let card = if self.wide {
            modal_island(&look)
                .top(px(look_motion::IN_RISE * (1.0 - progress)))
                .w(px(420.))
                .h(px(520.))
        } else {
            modal_sheet(&look)
                .top(px(look_motion::BOTTOM_TRAVEL * 1.4 * (1.0 - progress)))
                .w_full()
                .h(px(560.))
        };
        modal_layer(look_motion::DIM_ALPHA * progress)
            .id("tones-backdrop")
            .flex()
            .when(self.wide, |el| {
                el.items_center().justify_center().p(px(24.))
            })
            .when(!self.wide, |el| el.items_end().justify_center())
            .when(self.is_open(), |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close(cx);
                }))
            })
            .child(
                card.id("tones-card")
                    .relative()
                    .opacity(progress)
                    .max_h_full()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(header)
                    .child(list),
            )
    }
}

impl Render for TonePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.reveal.tick(now);
        motion::drive(window, self.reveal.running(now));
        if self.reveal.visible(now) {
            self.sheet(now, cx).into_any_element()
        } else {
            div().into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_person_s_own_tones_share_an_island_with_the_way_to_add_one() {
        let alone = lines(6, 0);
        assert_eq!(alone.len(), 8);
        assert_eq!(alone[5], Line::Tone(5, Segment::at(5, 6)));
        assert_eq!(alone[6..], [Line::OwnHeading, Line::Add]);
        let two = lines(1, 2);
        assert_eq!(two[0], Line::Tone(0, Segment::ALONE));
        let first = Segment {
            first: true,
            last: false,
        };
        let middle = Segment {
            first: false,
            last: false,
        };
        assert_eq!(
            two[2..],
            [Line::Tone(1, first), Line::Tone(2, middle), Line::Add]
        );
    }

    #[test]
    fn a_chosen_file_elsewhere_is_listed_while_it_is_there() {
        let here = AlarmTone::File(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md").into());
        let (denial, own) = scan(&here);
        assert_eq!(denial[0], AlarmTone::Silent);
        assert!(denial.contains(&AlarmTone::default()));
        assert_eq!(own.last(), Some(&here));
        let gone = AlarmTone::File("/nonexistent/gone.ogg".into());
        assert!(!scan(&gone).1.contains(&gone));
    }
}
