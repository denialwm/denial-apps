//! Video: files decoded with FFmpeg, on hardware where there is some, shown on
//! a surface of their own under the window, with sound through PipeWire.

mod audio;
mod media;
mod player;
mod still;
mod surface;

pub use player::{Event, Player};
pub use still::still;
pub use surface::Edges;
