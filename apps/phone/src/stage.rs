//! How screens come and go: which of the two drawn at once is which, where
//! their islands and groups are while one takes the other's place, and how
//! much of the window the on-screen keyboard covers.

use std::time::Instant;

use denial_look::{Tween, decelerate, ease_in_cubic, ease_out_cubic, motion, stagger};

/// Items past this many arrive together: further ones are off screen.
const STAGGERED: usize = 12;

/// Which of the screens drawn at once: the one shown, or the one leaving
/// during a switch, which takes no input.
#[derive(Clone, Copy, PartialEq)]
pub enum Layer {
    Shown,
    Leaving,
}

impl Layer {
    pub fn live(self) -> bool {
        self == Layer::Shown
    }
}

/// Where an island is drawn while its screen comes or goes: faded and moved
/// down by `offset` lp.
#[derive(Clone, Copy)]
pub struct Motion {
    pub opacity: f32,
    pub offset: f32,
}

/// How the shown screen came in: at launch, opened from another screen, or
/// back from one, which leaves meanwhile; between tabs, sliding in beside
/// the one that leaves.
pub struct Arrival<S> {
    pub clock: Tween,
    pub launch: bool,
    /// Back runs the opening in reverse: the leaving islands drop as they
    /// fade, and the arriving ones only fade in.
    pub back: bool,
    pub leaving: Option<S>,
    /// Between tabs: 1 when the shown tab is right of the leaving one, -1
    /// when it is left of it.
    pub slide: Option<f32>,
    /// The leaving screen had the bar of a call going on behind it.
    pub call_bar: bool,
}

pub const STILL: Motion = Motion {
    opacity: 1.0,
    offset: 0.0,
};

impl<S> Arrival<S> {
    /// Island `index`, counted from the one nearest where the eye starts.
    pub fn item(&self, index: usize, now: Instant) -> Motion {
        if self.slide.is_some() {
            return STILL;
        }
        let index = index.min(STAGGERED);
        let (t, rise) = if self.launch {
            let delay = stagger(motion::LAUNCH_DELAY, motion::LAUNCH_STEP, index);
            let t = self.clock.segment(delay, motion::LAUNCH).progress(now);
            (ease_out_cubic(t), motion::LAUNCH_RISE)
        } else {
            let delay = stagger(motion::OUT, motion::IN_STEP, index);
            let t = self.clock.segment(delay, motion::IN).progress(now);
            (decelerate(t), if self.back { 0.0 } else { motion::IN_RISE })
        };
        Motion {
            opacity: t,
            offset: rise * (1.0 - t),
        }
    }

    /// An island of the leaving screen.
    pub fn leaving_item(&self, now: Instant) -> Motion {
        if self.slide.is_some() {
            return STILL;
        }
        let gone = self.gone(now).unwrap_or(1.0);
        Motion {
            opacity: 1.0 - gone,
            offset: if self.back {
                motion::IN_RISE * gone
            } else {
                0.0
            },
        }
    }

    /// The contents of the glass groups.
    pub fn group(&self, now: Instant) -> f32 {
        if self.launch {
            self.clock.segment(0, motion::GROUP_FADE).progress(now)
        } else {
            let in_ = self.clock.segment(motion::GROUP_IN_DELAY, motion::GROUP_IN);
            in_.progress(now)
        }
    }

    /// The bottom zone: it fades in at launch and rises in on a switch.
    pub fn bottom(&self, now: Instant) -> Motion {
        if self.slide.is_some() {
            return STILL;
        }
        if self.launch {
            return Motion {
                opacity: self.group(now),
                offset: 0.0,
            };
        }
        let t = decelerate(
            self.clock
                .segment(motion::BOTTOM_DELAY, motion::IN)
                .progress(now),
        );
        Motion {
            opacity: t,
            offset: motion::BOTTOM_TRAVEL * (1.0 - t),
        }
    }

    /// The bottom zone of the leaving screen, dropping away as it fades.
    pub fn leaving_bottom(&self, now: Instant) -> Motion {
        if self.slide.is_some() {
            return STILL;
        }
        let gone = self.gone(now).unwrap_or(1.0);
        Motion {
            opacity: 1.0 - gone,
            offset: motion::BOTTOM_TRAVEL * gone,
        }
    }

    /// How far the leaving screen is gone, 0 to 1, while it shows.
    pub fn gone(&self, now: Instant) -> Option<f32> {
        self.leaving.as_ref()?;
        if self.slide.is_some() {
            let slid = self.clock.segment(0, motion::SLIDE).progress(now);
            return (slid < 1.0).then(|| decelerate(slid));
        }
        let gone = self.clock.segment(0, motion::OUT).progress(now);
        (gone < 1.0).then(|| ease_in_cubic(gone))
    }

    /// How far a screen of `layer` is moved sideways, lp, while the tabs
    /// slide in a window `width` wide.
    pub fn shift(&self, layer: Layer, width: f32, now: Instant) -> f32 {
        let (Some(direction), Some(slid)) = (self.slide, self.gone(now)) else {
            return 0.0;
        };
        match layer {
            Layer::Shown => direction * width * (1.0 - slid),
            Layer::Leaving => -direction * width * slid,
        }
    }

    pub fn running(&self, now: Instant) -> bool {
        if self.slide.is_some() {
            return self.clock.segment(motion::SLIDE, 0).running(now);
        }
        let end = if self.launch {
            stagger(motion::LAUNCH_DELAY, motion::LAUNCH_STEP, STAGGERED) + motion::LAUNCH
        } else {
            stagger(motion::OUT, motion::IN_STEP, STAGGERED) + motion::IN
        };
        self.clock.segment(end, 0).running(now)
    }
}

/// How much of the window the on-screen keyboard covers, in lp, as the shell
/// moves it from `from` to `to` over `motion`.
#[derive(Clone, Copy)]
pub struct Keyboard {
    pub from: f32,
    pub to: f32,
    pub motion: Tween,
}

impl Keyboard {
    /// The height now, decelerating like the shell's keyboard.
    pub fn height(&self, now: Instant) -> f32 {
        denial_look::lerp(
            self.from,
            self.to,
            ease_out_cubic(self.motion.progress(now)),
        )
    }
}
