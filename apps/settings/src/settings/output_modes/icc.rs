//! The selected display's ICC color profile, through Denial's `color.icc`
//! methods. Denial keeps a profile by the display's EDID identity, so it
//! follows the monitor from connector to connector.

use std::path::PathBuf;

use denial_look_gpui::island;
use gpui::{Context, Div, PathPromptOptions, SharedString, prelude::*};

use super::super::{Dialog, Settings};
use crate::denial::{IccOutput, IccProfile};
use denial_look::words::tr;

/// The profile's line under its name: what Denial took from it and where
/// its curves are when they are not applied.
fn detail(profile: &IccProfile) -> Option<SharedString> {
    let curves = match profile.curves.as_deref() {
        Some("refused") => Some("The display driver refused its calibration curves."),
        Some("no_gamma_lut") => Some("This display has no gamma table for its calibration curves."),
        Some("correction_off") => Some("Color correction is off."),
        Some("hdr") => Some("The display shows HDR; the profile applies in SDR."),
        _ => None,
    };
    let table = profile
        .gamut_from_table
        .then_some("Gamut and tone curves measured from its lookup table.");
    match (table, curves) {
        (Some(table), Some(curves)) => Some(format!("{table} {curves}").into()),
        (one, other) => one.or(other).map(SharedString::from),
    }
}

impl Settings {
    /// The selected display's profile, from the last reading.
    fn icc_output(&self, name: &str) -> Option<&IccOutput> {
        self.output_modes
            .icc
            .iter()
            .find(|each| each.output == name)
    }

    /// The color profile island for `output`; None while Denial has not said
    /// or the display has no EDID to keep a profile for.
    pub(super) fn icc_island(
        &self,
        output: &str,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = self.icc_output(output)?;
        state.display.as_ref()?;
        let value: SharedString = match &state.profile {
            Some(profile) => profile
                .description
                .clone()
                .or_else(|| {
                    profile
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_default()
                .into(),
            None => "None".into(),
        };
        let row = self
            .row(
                "output-icc",
                None,
                "Color profile",
                state.profile.as_ref().and_then(detail),
                (true, true),
            )
            .child(self.value(value))
            .child(self.chevron());
        let name = output.to_owned();
        Some(
            island(&self.look)
                .child(self.live(row, live, cx, move |this, _, cx| this.choose_icc(&name, cx))),
        )
    }

    fn choose_icc(&mut self, output: &str, cx: &mut Context<Self>) {
        let assigned = self
            .icc_output(output)
            .is_some_and(|state| state.profile.is_some());
        let mut options: Vec<SharedString> = vec!["Choose a profile file".into()];
        if assigned {
            options.push("No profile".into());
        }
        let output = output.to_owned();
        let picked = options.len();
        self.show(
            Dialog::Pick {
                title: "Color profile".into(),
                options,
                picked,
                pick: std::rc::Rc::new(move |this, option, _, cx| match option {
                    0 => this.pick_icc_file(output.clone(), cx),
                    _ => this.set_icc(output.clone(), None, cx),
                }),
            },
            cx,
        );
    }

    fn pick_icc_file(&mut self, output: String, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an ICC profile".into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |view, cx| {
                        view.note("Could not open the file picker", cx)
                    });
                    return;
                }
            };
            if let Some(path) = path {
                let _ = this.update(cx, |view, cx| view.set_icc(output, Some(path), cx));
            }
        })
        .detach();
    }

    fn set_icc(&mut self, output: String, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            let result = link.set_icc(&output, path.as_deref()).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(outputs) => {
                    view.output_modes.icc = outputs;
                    cx.notify();
                }
                Err(refusal) => view.note(
                    tr("Could not use the profile: {why}").replace("{why}", &refusal.0),
                    cx,
                ),
            });
        })
        .detach();
    }
}
