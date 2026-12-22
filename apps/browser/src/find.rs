//! Looks something up in the page: a field in the place of the address, with
//! how often it is there and buttons to the one before and the next.

use denial_look::mobile::TOUCH;
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{Icon, control_fill, control_radius, icon, say, solid};
use gpui::{
    Context, Div, Entity, Focusable, SharedString, Subscription, Window, div, prelude::*, px,
};

use crate::browser::Browser;

pub struct Find {
    pub tab: i64,
    field: Entity<TextInput>,
    /// What Firefox was asked for.
    text: String,
    /// Which one is shown, of how many.
    found: Option<(i64, i64)>,
    _subscriptions: [Subscription; 2],
}

impl Browser {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| TextInput::new(say("Find in page"), &self.look, 1, cx));
        let subscriptions = [
            cx.observe(&field, |this, field, cx| {
                let text = field.read(cx).text();
                if let Some(find) = &mut this.find
                    && find.text != text
                {
                    find.text = text.to_owned();
                    find.found = None;
                    if let Some(engine) = &this.engine {
                        engine.find(find.tab, text, false);
                    }
                    cx.notify();
                }
            }),
            cx.subscribe(&field, |this, _, _: &Submitted, _| this.find_on(false)),
        ];
        window.focus(&field.focus_handle(cx), cx);
        self.find = Some(Find {
            tab: self.current,
            field,
            text: String::new(),
            found: None,
            _subscriptions: subscriptions,
        });
        self.page_typed_in(false);
        cx.notify();
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.take() else {
            return;
        };
        if let Some(engine) = &self.engine {
            engine.find(find.tab, "", false);
        }
        window.focus(&self.focus_handle, cx);
        self.page_typed_in(true);
        cx.notify();
    }

    pub(crate) fn found(&mut self, tab: i64, at: i64, of: i64) {
        if let Some(find) = self.find.as_mut().filter(|find| find.tab == tab) {
            find.found = Some((at, of));
        }
    }

    /// On to the next, or the one before.
    fn find_on(&self, before: bool) {
        if let (Some(engine), Some(find)) = (&self.engine, &self.find)
            && !find.text.is_empty()
        {
            engine.find(find.tab, &find.text, before);
        }
    }

    /// The bar while something is looked for.
    pub(crate) fn find_bar(&self, find: &Find, row: Div, cx: &mut Context<Self>) -> Div {
        let secondary = solid(self.look.palette.secondary);
        let focus = find.field.focus_handle(cx);
        let count: Option<SharedString> = find
            .found
            .filter(|_| !find.text.is_empty())
            .map(|(at, of)| format!("{at}/{of}").into());
        let step = |id, before, turn: f32, cx: &mut Context<Self>| {
            self.press(id, cx, move |this, _, _| this.find_on(before))
                .child(
                    icon(Icon::Chevron, px(20.), solid(self.look.palette.foreground))
                        .with_transformation(gpui::Transformation::rotate(gpui::percentage(turn))),
                )
        };
        row.child(
            self.button("find-close", Icon::Close, cx, |this, window, cx| {
                this.close_find(window, cx)
            }),
        )
        .child(
            div()
                .id("find")
                .flex_1()
                .min_w_0()
                .h(px(TOUCH))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(11.))
                .rounded(control_radius(&self.look))
                .bg(control_fill(&self.look))
                .on_click(move |_, window, cx| window.focus(&focus, cx))
                .child(div().flex_1().min_w_0().child(find.field.clone()))
                .children(
                    count.map(|count| div().text_size(px(13.)).text_color(secondary).child(count)),
                ),
        )
        .child(step("find-before", true, 0.75, cx))
        .child(step("find-next", false, 0.25, cx))
    }
}
