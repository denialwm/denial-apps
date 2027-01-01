//! The apps' icons: 24-unit stroked outlines in one color. An app serves them
//! by passing `Assets` to `Application::with_assets`.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString, Svg, prelude::*, svg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Accessibility,
    Airplane,
    Alert,
    Android,
    Apps,
    Archive,
    Back,
    Backspace,
    Battery,
    Bell,
    BellOff,
    Block,
    Bluetooth,
    Chevron,
    Close,
    Computer,
    Copy,
    Delete,
    Delivered,
    Display,
    DoNotDisturb,
    Fingerprint,
    Flip,
    Gamepad,
    Gridlines,
    HangUp,
    Headphones,
    Hold,
    Hotspot,
    Incoming,
    Info,
    Keyboard,
    Keypad,
    Language,
    Location,
    Lock,
    Message,
    Missed,
    Moon,
    More,
    Mouse,
    Mute,
    Network,
    New,
    Outgoing,
    Palette,
    Person,
    Phone,
    Photos,
    Pin,
    Progress,
    Read,
    Recent,
    Retry,
    Search,
    Send,
    Settings,
    Share,
    Shield,
    Sim,
    Speaker,
    Star,
    Starred,
    Storage,
    Timer,
    Unarchive,
    Unread,
    Update,
    Vibrate,
    Wifi,
    WifiFair,
    WifiGood,
    Minus,
    Plus,
    FitScreen,
    WifiWeak,
    Code,
    Device,
    Key,
    Layout,
    Power,
    Cup,
    Heart,
    Sun,
    File,
    Folder,
    FolderFilled,
    Home,
    ArrowUp,
    FolderPlus,
    Cut,
    Paste,
    Sort,
    List,
    Image,
    Video,
    Audio,
    Document,
    Eye,
    EyeOff,
    ExternalLink,
    Move,
    Private,
    Extension,
    MoreVertical,
    ChevronUp,
    ChevronDown,
    PictureInPicture,
    Microphone,
    Flash,
    FlashAuto,
    FlashOff,
    Torch,
    Hdr,
    Night,
    Sliders,
    Level,
    Histogram,
    Unlock,
    Raw,
    Play,
    Stop,
    Camera,
    Aperture,
}

const ALL: [Icon; 124] = [
    Icon::Accessibility,
    Icon::Airplane,
    Icon::Alert,
    Icon::Android,
    Icon::Apps,
    Icon::Archive,
    Icon::Back,
    Icon::Backspace,
    Icon::Battery,
    Icon::Bell,
    Icon::BellOff,
    Icon::Block,
    Icon::Bluetooth,
    Icon::Chevron,
    Icon::Close,
    Icon::Computer,
    Icon::Copy,
    Icon::Delete,
    Icon::Delivered,
    Icon::Display,
    Icon::DoNotDisturb,
    Icon::Fingerprint,
    Icon::Flip,
    Icon::Gamepad,
    Icon::Gridlines,
    Icon::HangUp,
    Icon::Headphones,
    Icon::Hold,
    Icon::Hotspot,
    Icon::Incoming,
    Icon::Info,
    Icon::Keyboard,
    Icon::Keypad,
    Icon::Language,
    Icon::Location,
    Icon::Lock,
    Icon::Message,
    Icon::Missed,
    Icon::Moon,
    Icon::More,
    Icon::Mouse,
    Icon::Mute,
    Icon::Network,
    Icon::New,
    Icon::Outgoing,
    Icon::Palette,
    Icon::Person,
    Icon::Phone,
    Icon::Photos,
    Icon::Pin,
    Icon::Progress,
    Icon::Read,
    Icon::Recent,
    Icon::Retry,
    Icon::Search,
    Icon::Send,
    Icon::Settings,
    Icon::Share,
    Icon::Shield,
    Icon::Sim,
    Icon::Speaker,
    Icon::Star,
    Icon::Starred,
    Icon::Storage,
    Icon::Timer,
    Icon::Unarchive,
    Icon::Unread,
    Icon::Update,
    Icon::Vibrate,
    Icon::Wifi,
    Icon::WifiFair,
    Icon::WifiGood,
    Icon::Minus,
    Icon::Plus,
    Icon::FitScreen,
    Icon::WifiWeak,
    Icon::Code,
    Icon::Device,
    Icon::Key,
    Icon::Layout,
    Icon::Power,
    Icon::Cup,
    Icon::Heart,
    Icon::Sun,
    Icon::File,
    Icon::Folder,
    Icon::FolderFilled,
    Icon::Home,
    Icon::ArrowUp,
    Icon::FolderPlus,
    Icon::Cut,
    Icon::Paste,
    Icon::Sort,
    Icon::List,
    Icon::Image,
    Icon::Video,
    Icon::Audio,
    Icon::Document,
    Icon::Eye,
    Icon::EyeOff,
    Icon::ExternalLink,
    Icon::Move,
    Icon::Private,
    Icon::Extension,
    Icon::MoreVertical,
    Icon::ChevronUp,
    Icon::ChevronDown,
    Icon::PictureInPicture,
    Icon::Microphone,
    Icon::Flash,
    Icon::FlashAuto,
    Icon::FlashOff,
    Icon::Torch,
    Icon::Hdr,
    Icon::Night,
    Icon::Sliders,
    Icon::Level,
    Icon::Histogram,
    Icon::Unlock,
    Icon::Raw,
    Icon::Play,
    Icon::Stop,
    Icon::Camera,
    Icon::Aperture,
];

impl Icon {
    fn name(self) -> &'static str {
        match self {
            Icon::Accessibility => "accessibility",
            Icon::Airplane => "airplane",
            Icon::Alert => "alert",
            Icon::Android => "android",
            Icon::Apps => "apps",
            Icon::Archive => "archive",
            Icon::Back => "back",
            Icon::Backspace => "backspace",
            Icon::Battery => "battery",
            Icon::Bell => "bell",
            Icon::BellOff => "bell-off",
            Icon::Block => "block",
            Icon::Bluetooth => "bluetooth",
            Icon::Chevron => "chevron",
            Icon::Close => "close",
            Icon::Computer => "computer",
            Icon::Copy => "copy",
            Icon::Delete => "delete",
            Icon::Delivered => "delivered",
            Icon::Display => "display",
            Icon::DoNotDisturb => "do-not-disturb",
            Icon::Fingerprint => "fingerprint",
            Icon::Flip => "flip",
            Icon::Gamepad => "gamepad",
            Icon::Gridlines => "gridlines",
            Icon::HangUp => "hang-up",
            Icon::Headphones => "headphones",
            Icon::Hold => "hold",
            Icon::Hotspot => "hotspot",
            Icon::Incoming => "incoming",
            Icon::Info => "info",
            Icon::Keyboard => "keyboard",
            Icon::Keypad => "keypad",
            Icon::Language => "language",
            Icon::Location => "location",
            Icon::Lock => "lock",
            Icon::Message => "message",
            Icon::Missed => "missed",
            Icon::Moon => "moon",
            Icon::More => "more",
            Icon::Mouse => "mouse",
            Icon::Mute => "mute",
            Icon::Network => "network",
            Icon::New => "new",
            Icon::Outgoing => "outgoing",
            Icon::Palette => "palette",
            Icon::Person => "person",
            Icon::Phone => "phone",
            Icon::Photos => "photos",
            Icon::Pin => "pin",
            Icon::Progress => "progress",
            Icon::Read => "read",
            Icon::Recent => "recent",
            Icon::Retry => "retry",
            Icon::Search => "search",
            Icon::Send => "send",
            Icon::Settings => "settings",
            Icon::Share => "share",
            Icon::Shield => "shield",
            Icon::Sim => "sim",
            Icon::Speaker => "speaker",
            Icon::Star => "star",
            Icon::Starred => "starred",
            Icon::Storage => "storage",
            Icon::Timer => "timer",
            Icon::Unarchive => "unarchive",
            Icon::Unread => "unread",
            Icon::Update => "update",
            Icon::Vibrate => "vibrate",
            Icon::Wifi => "wifi",
            Icon::WifiFair => "wifi-fair",
            Icon::WifiGood => "wifi-good",
            Icon::Minus => "minus",
            Icon::Plus => "plus",
            Icon::FitScreen => "fit-screen",
            Icon::WifiWeak => "wifi-weak",
            Icon::Code => "code",
            Icon::Device => "device",
            Icon::Key => "key",
            Icon::Layout => "layout",
            Icon::Power => "power",
            Icon::Cup => "cup",
            Icon::Heart => "heart",
            Icon::Sun => "sun",
            Icon::File => "file",
            Icon::Folder => "folder",
            Icon::FolderFilled => "folder-filled",
            Icon::Home => "home",
            Icon::ArrowUp => "arrow-up",
            Icon::FolderPlus => "folder-plus",
            Icon::Cut => "cut",
            Icon::Paste => "paste",
            Icon::Sort => "sort",
            Icon::List => "list",
            Icon::Image => "image",
            Icon::Video => "video",
            Icon::Audio => "audio",
            Icon::Document => "document",
            Icon::Eye => "eye",
            Icon::EyeOff => "eye-off",
            Icon::ExternalLink => "external-link",
            Icon::Move => "move",
            Icon::Private => "private",
            Icon::Extension => "extension",
            Icon::MoreVertical => "more-vertical",
            Icon::ChevronUp => "chevron-up",
            Icon::ChevronDown => "chevron-down",
            Icon::PictureInPicture => "picture-in-picture",
            Icon::Microphone => "microphone",
            Icon::Flash => "flash",
            Icon::FlashAuto => "flash-auto",
            Icon::FlashOff => "flash-off",
            Icon::Torch => "torch",
            Icon::Hdr => "hdr",
            Icon::Night => "night",
            Icon::Sliders => "sliders",
            Icon::Level => "level",
            Icon::Histogram => "histogram",
            Icon::Unlock => "unlock",
            Icon::Raw => "raw",
            Icon::Play => "play",
            Icon::Stop => "stop",
            Icon::Camera => "camera",
            Icon::Aperture => "aperture",
        }
    }

    /// The shapes inside the 24-unit square.
    fn shapes(self) -> &'static str {
        match self {
            Icon::Accessibility => {
                r#"<circle cx="12" cy="4.5" r="1.5"/><path d="M5 8.5l7 1.5 7-1.5M12 10v4.5M12 14.5l-3.5 6.5M12 14.5l3.5 6.5"/>"#
            }
            Icon::Airplane => {
                r#"<path d="M10.5 3.5a1.5 1.5 0 013 0V9l7.5 4.5v2l-7.5-2.3V18l2 1.5V21L12 20l-3.5 1v-1.5l2-1.5v-4.8L3 15.5v-2L10.5 9z"/>"#
            }
            Icon::Alert => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16.5v.5"/>"#,
            Icon::Android => {
                r#"<path d="M4.5 18a7.5 7.5 0 0115 0z"/><path d="M8 11.5L6 8.5M16 11.5l2-3M9.5 14.5v.5M14.5 14.5v.5"/>"#
            }
            Icon::Apps => {
                r#"<circle cx="7" cy="7" r="2.5"/><circle cx="17" cy="7" r="2.5"/><circle cx="7" cy="17" r="2.5"/><circle cx="17" cy="17" r="2.5"/>"#
            }
            Icon::Archive => {
                r#"<rect x="3" y="4" width="18" height="5" rx="1"/><path d="M5 9v10h14V9M10 13h4"/>"#
            }
            Icon::Back => r#"<path d="M15 5l-7 7 7 7"/>"#,
            Icon::Backspace => r#"<path d="M9 5h11v14H9l-6-7z"/><path d="M12 9l5 6M17 9l-5 6"/>"#,
            Icon::Battery => {
                r#"<rect x="7" y="4" width="10" height="17" rx="2"/><path d="M10 2.5h4M10 13h4M10 17h4"/>"#
            }
            Icon::Bell => {
                r#"<path d="M6 16v-5a6 6 0 0112 0v5l1.5 2h-15z"/><path d="M10 20.5a2 2 0 004 0"/>"#
            }
            Icon::BellOff => {
                r#"<path d="M8.5 6.1A6 6 0 0118 11v3.5M16.5 18h-12L6 16v-5a6 6 0 01.3-1.9"/><path d="M10 20.5a2 2 0 004 0M4 4l16 16"/>"#
            }
            Icon::Block => r#"<circle cx="12" cy="12" r="8.5"/><path d="M6 6l12 12"/>"#,
            Icon::Bluetooth => r#"<path d="M7 7l10 10-5 4V3l5 4L7 17"/>"#,
            Icon::Chevron => r#"<path d="M9 5l7 7-7 7"/>"#,
            Icon::Close => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
            Icon::Computer => {
                r#"<rect x="3" y="4.5" width="18" height="12" rx="1.5"/><path d="M8.5 20h7M12 16.5V20"/>"#
            }
            Icon::Copy => {
                r#"<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M4 16V4h12"/>"#
            }
            Icon::Delete => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>"#,
            Icon::Delivered => r#"<circle cx="12" cy="12" r="9"/><path d="M7.5 12.5l3 3 6-6.5"/>"#,
            Icon::Display => {
                r#"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/>"#
            }
            Icon::DoNotDisturb => r#"<circle cx="12" cy="12" r="8.5"/><path d="M8 12h8"/>"#,
            Icon::Fingerprint => {
                r#"<path d="M4.5 9a8.5 8.5 0 0115 0M6 16.5c.6-1.5 1-3 1-4.5a5 5 0 0110 0c0 1.5-.1 3-.4 4.4M9.5 20.5c1-2 1.5-4.5 1.5-8.5a1 1 0 012 0c0 2-.2 3.8-.6 5.5"/>"#
            }
            Icon::Flip => {
                r#"<path d="M19.5 10A8 8 0 0 0 5.7 7M4.5 14a8 8 0 0 0 13.8 3"/><path d="M5 3v4h4M19 21v-4h-4"/>"#
            }
            Icon::Gamepad => {
                r#"<path d="M7 7h10a4.5 4.5 0 014.4 5.5l-1 4.3a2.5 2.5 0 01-4.2 1.2L14 16h-4l-2.2 2a2.5 2.5 0 01-4.2-1.2l-1-4.3A4.5 4.5 0 017 7z"/><path d="M8 10v4M6 12h4M16 11v.5M17.5 13v.5"/>"#
            }
            Icon::Gridlines => {
                r#"<rect x="3.5" y="3.5" width="17" height="17" rx="2"/><path d="M9.2 3.5v17M14.8 3.5v17M3.5 9.2h17M3.5 14.8h17"/>"#
            }
            Icon::HangUp => {
                r#"<path transform="rotate(135 12 12)" d="M6 3h3l2 5-2.5 1.5a11 11 0 006 6L16 13l5 2v3a2 2 0 01-2 2A16 16 0 014 5a2 2 0 012-2z"/>"#
            }
            Icon::Headphones => {
                r#"<path d="M4 17v-4a8 8 0 0116 0v4"/><rect x="3.5" y="14" width="4" height="6.5" rx="1.5"/><rect x="16.5" y="14" width="4" height="6.5" rx="1.5"/>"#
            }
            Icon::Hold => r#"<path d="M9 5v14M15 5v14"/>"#,
            Icon::Hotspot => {
                r#"<circle cx="12" cy="12" r="1.5"/><path d="M8.5 15.5a5 5 0 010-7M15.5 8.5a5 5 0 010 7M5.6 18.4a9 9 0 010-12.8M18.4 5.6a9 9 0 010 12.8"/>"#
            }
            Icon::Incoming => r#"<path d="M17 7L7 17M7 9v8h8"/>"#,
            Icon::Info => r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.5"/>"#,
            Icon::Keyboard => {
                r#"<rect x="2.5" y="6" width="19" height="12" rx="1.5"/><path d="M6 9.5h.5M9.5 9.5h.5M13.5 9.5h.5M17.5 9.5h.5M6 12h.5M9.5 12h.5M13.5 12h.5M17.5 12h.5M8 15h8"/>"#
            }
            Icon::Keypad => {
                r#"<circle cx="6" cy="5" r="1"/><circle cx="12" cy="5" r="1"/><circle cx="18" cy="5" r="1"/><circle cx="6" cy="11" r="1"/><circle cx="12" cy="11" r="1"/><circle cx="18" cy="11" r="1"/><circle cx="6" cy="17" r="1"/><circle cx="12" cy="17" r="1"/><circle cx="18" cy="17" r="1"/><circle cx="12" cy="22" r="1"/>"#
            }
            Icon::Language => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/>"#
            }
            Icon::Location => {
                r#"<path d="M12 21s-6.5-6-6.5-11a6.5 6.5 0 0113 0c0 5-6.5 11-6.5 11z"/><circle cx="12" cy="10" r="2.5"/>"#
            }
            Icon::Lock => {
                r#"<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 018 0v3"/>"#
            }
            Icon::Message => r#"<path d="M4 5h16v11H9l-5 4z"/>"#,
            Icon::Missed => r#"<path d="M4 8l7 7 7-7M13 8h5v5"/>"#,
            Icon::Moon => r#"<path d="M20 14.5A8 8 0 119.5 4 6.5 6.5 0 0020 14.5z"/>"#,
            Icon::More => {
                r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#
            }
            Icon::Mouse => {
                r#"<rect x="6" y="3" width="12" height="18" rx="6"/><path d="M12 6.5v3.5"/>"#
            }
            Icon::Mute => {
                r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0014 0M12 18v3M4 4l16 16"/>"#
            }
            Icon::Network => r#"<path d="M5 19v-3M10 19v-7M15 19v-10M20 19V5"/>"#,
            Icon::New => r#"<path d="M4 20h4L19 9l-4-4L4 16z"/><path d="M13.5 6.5l4 4"/>"#,
            Icon::Outgoing => r#"<path d="M7 17L17 7M9 7h8v8"/>"#,
            Icon::Palette => {
                r#"<path d="M12 3a9 9 0 100 18c1.2 0 1.8-.9 1.4-2l-.4-1a1.7 1.7 0 011.6-2.3H17a4 4 0 004-4c0-4.8-4-8.7-9-8.7z"/><path d="M7.5 11v.5M10.5 7v.5M15 7.5v.5"/>"#
            }
            Icon::Person => r#"<circle cx="12" cy="8" r="4"/><path d="M4 20a8 8 0 0116 0"/>"#,
            Icon::Phone => {
                r#"<path d="M6 3h3l2 5-2.5 1.5a11 11 0 006 6L16 13l5 2v3a2 2 0 01-2 2A16 16 0 014 5a2 2 0 012-2z"/>"#
            }
            Icon::Photos => {
                r#"<rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/>"#
            }
            Icon::Pin => r#"<path d="M9 4h6l-1 6 4 4H6l4-4z"/><path d="M12 14v6"/>"#,
            Icon::Progress => r#"<path d="M12 3a9 9 0 1 1-9 9"/>"#,
            Icon::Read => r#"<path d="M4.5 12.5l5 5L20 7"/>"#,
            Icon::Recent => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#,
            Icon::Retry => r#"<path d="M4 12a8 8 0 1 0 2.5-5.8M4 4v5h5"/>"#,
            Icon::Search => r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>"#,
            Icon::Send => r#"<path d="M5 12h13M13 6l6 6-6 6"/>"#,
            Icon::Settings => {
                r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#
            }
            Icon::Share => {
                r#"<circle cx="6" cy="12" r="2.5"/><circle cx="18" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.2 10.8l7.6-3.6M8.2 13.2l7.6 3.6"/>"#
            }
            Icon::Shield => {
                r#"<path d="M12 3l7.5 3v5.5c0 4.5-3.2 8.2-7.5 9.5-4.3-1.3-7.5-5-7.5-9.5V6z"/>"#
            }
            Icon::Sim => r#"<path d="M7 3h7l4 4v14H7z"/><path d="M10 12h5v5h-5z"/>"#,
            Icon::Speaker => {
                r#"<path d="M4 9h4l5-4v14l-5-4H4z"/><path d="M16.5 8.5a5 5 0 010 7M19 6a8.5 8.5 0 010 12"/>"#
            }
            Icon::Star => {
                r#"<path d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z"/>"#
            }
            Icon::Starred => {
                r#"<path fill="black" d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z"/>"#
            }
            Icon::Storage => {
                r#"<ellipse cx="12" cy="6" rx="7.5" ry="2.5"/><path d="M4.5 6v12c0 1.4 3.4 2.5 7.5 2.5s7.5-1.1 7.5-2.5V6M4.5 12c0 1.4 3.4 2.5 7.5 2.5s7.5-1.1 7.5-2.5"/>"#
            }
            Icon::Timer => r#"<circle cx="12" cy="13" r="8"/><path d="M12 9v4l2.5 2M9.5 2.5h5"/>"#,
            Icon::Unarchive => {
                r#"<rect x="3" y="4" width="18" height="5" rx="1"/><path d="M5 9v10h14V9M12 17v-5M9.5 14.5L12 12l2.5 2.5"/>"#
            }
            Icon::Unread => {
                r#"<path d="M4 5h9M4 5v11h5l-4 4v-4M20 11v5H9"/><circle cx="18" cy="6" r="2.5"/>"#
            }
            Icon::Update => r#"<path d="M12 3.5v11M7.5 10l4.5 4.5 4.5-4.5M5 20h14"/>"#,
            Icon::Vibrate => {
                r#"<rect x="8" y="4" width="8" height="16" rx="1.5"/><path d="M4.5 8v8M19.5 8v8M2 10v4M22 10v4"/>"#
            }
            Icon::Wifi => {
                r#"<path d="M2.5 9a14 14 0 0119 0M5.5 12.5a9.5 9.5 0 0113 0M8.5 16a5 5 0 017 0M12 19.5v.5"/>"#
            }
            Icon::WifiFair => {
                r#"<path d="M12 19.5v.5 M8.5 16a5 5 0 017 0"/><path stroke-opacity=".3" d="M5.5 12.5a9.5 9.5 0 0113 0 M2.5 9a14 14 0 0119 0"/>"#
            }
            Icon::WifiGood => {
                r#"<path d="M12 19.5v.5 M8.5 16a5 5 0 017 0 M5.5 12.5a9.5 9.5 0 0113 0"/><path stroke-opacity=".3" d="M2.5 9a14 14 0 0119 0"/>"#
            }
            Icon::Minus => r#"<path d="M5 12h14"/>"#,
            Icon::Plus => r#"<path d="M5 12h14M12 5v14"/>"#,
            Icon::FitScreen => {
                r#"<path d="M9 4H4v5m11-5h5v5M4 15v5h5m11-5v5h-5"/><rect x="8" y="8" width="8" height="8" rx="1"/>"#
            }
            Icon::WifiWeak => {
                r#"<path d="M12 19.5v.5"/><path stroke-opacity=".3" d="M8.5 16a5 5 0 017 0 M5.5 12.5a9.5 9.5 0 0113 0 M2.5 9a14 14 0 0119 0"/>"#
            }
            Icon::Code => {
                r#"<path d="M8.5 7.5L4 12l4.5 4.5M15.5 7.5L20 12l-4.5 4.5M13.5 5l-3 14"/>"#
            }
            Icon::Device => {
                r#"<rect x="7" y="3" width="10" height="18" rx="2"/><path d="M11 18h2"/>"#
            }
            Icon::Key => r#"<circle cx="8" cy="16" r="4"/><path d="M11 13l8.5-8.5M16 8l2.5 2.5"/>"#,
            Icon::Layout => {
                r#"<rect x="3.5" y="4" width="17" height="16" rx="2"/><path d="M3.5 9h17M10 9v11"/>"#
            }
            Icon::Power => r#"<path d="M12 3.5v8M7 6.5a8 8 0 1010 0"/>"#,
            Icon::Cup => {
                r#"<path d="M5 8h11v6a4 4 0 01-4 4H9a4 4 0 01-4-4z"/><path d="M16 9.5h1.5a2.5 2.5 0 010 5H16"/>"#
            }
            Icon::Heart => {
                r#"<path d="M12 20s-7.5-4.6-7.5-10.2A4.3 4.3 0 0112 7a4.3 4.3 0 017.5 2.8C19.5 15.4 12 20 12 20z"/>"#
            }
            Icon::Sun => {
                r#"<circle cx="12" cy="12" r="4" fill="black" stroke="none"/><path d="M12 3v2.5M12 18.5V21M3 12h2.5M18.5 12H21M5.6 5.6l1.8 1.8M16.6 16.6l1.8 1.8M18.4 5.6l-1.8 1.8M7.4 16.6l-1.8 1.8"/>"#
            }
            Icon::File => r#"<path d="M6 3h8l5 5v13H6z"/><path d="M14 3v5h5"/>"#,
            Icon::Folder => {
                r#"<path d="M3 6.5A1.5 1.5 0 014.5 5H9l2 2.5h8.5A1.5 1.5 0 0121 9v9.5a1.5 1.5 0 01-1.5 1.5h-15A1.5 1.5 0 013 18.5z"/>"#
            }
            Icon::FolderFilled => {
                r#"<path fill="black" d="M3 6.5A1.5 1.5 0 014.5 5H9l2 2.5h8.5A1.5 1.5 0 0121 9v9.5a1.5 1.5 0 01-1.5 1.5h-15A1.5 1.5 0 013 18.5z"/>"#
            }
            Icon::Private => {
                r#"<path d="M3 11h18M6 11l1.6-6h8.8L18 11"/><circle cx="7" cy="16.5" r="2.8"/><circle cx="17" cy="16.5" r="2.8"/><path d="M9.8 16c1.4-.8 3-.8 4.4 0"/>"#
            }
            Icon::Extension => {
                r#"<path d="M9.5 6.5a2.3 2.3 0 0 1 4.6 0H18v4.2a2.3 2.3 0 0 1 0 4.6V20h-4.4a2.3 2.3 0 0 0-4.6 0H5v-4.7a2.3 2.3 0 0 0 0-4.6V6.5z"/>"#
            }
            Icon::Home => r#"<path d="M4 10.5L12 4l8 6.5V20h-5v-6H9v6H4z"/>"#,
            Icon::ArrowUp => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
            Icon::FolderPlus => {
                r#"<path d="M3 6.5A1.5 1.5 0 014.5 5H9l2 2.5h8.5A1.5 1.5 0 0121 9v9.5a1.5 1.5 0 01-1.5 1.5h-15A1.5 1.5 0 013 18.5z"/><path d="M12 11v6M9 14h6"/>"#
            }
            Icon::Cut => {
                r#"<circle cx="6.5" cy="7" r="2.5"/><circle cx="6.5" cy="17" r="2.5"/><path d="M8.6 8.5L20 18M8.6 15.5L20 6"/>"#
            }
            Icon::Paste => {
                r#"<rect x="8" y="3" width="8" height="4" rx="1"/><path d="M16 5h2a2 2 0 012 2v12a2 2 0 01-2 2H6a2 2 0 01-2-2V7a2 2 0 012-2h2"/>"#
            }
            Icon::Sort => r#"<path d="M4 7h16M7 12h10M10 17h4"/>"#,
            Icon::List => r#"<path d="M8 6h12M8 12h12M8 18h12M4 6h.5M4 12h.5M4 18h.5"/>"#,
            Icon::Image => {
                r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><circle cx="9" cy="9.5" r="1.5"/><path d="M20.5 15.5l-4.5-4.5-6.5 6.5M11.5 15.5l-2.5-2.5-5.5 5.5"/>"#
            }
            Icon::Video => {
                r#"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M10 9.5l5 2.5-5 2.5z"/>"#
            }
            Icon::Audio => {
                r#"<path d="M9 17.5V6l10-2v11.5"/><circle cx="6.5" cy="17.5" r="2.5"/><circle cx="16.5" cy="15.5" r="2.5"/>"#
            }
            Icon::Document => {
                r#"<path d="M6 3h8l5 5v13H6z"/><path d="M14 3v5h5M9.5 12.5h5M9.5 16h5"/>"#
            }
            Icon::Eye => {
                r#"<path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z"/><circle cx="12" cy="12" r="2.5"/>"#
            }
            Icon::EyeOff => {
                r#"<path d="M17.5 17.5A10.2 10.2 0 0112 19c-6 0-9.5-7-9.5-7a17 17 0 014.4-5.1M9.8 6.3A9 9 0 0112 6c6 0 9.5 6 9.5 6a17.5 17.5 0 01-2.2 3.2M3 3l18 18"/>"#
            }
            Icon::ExternalLink => {
                r#"<path d="M14 4h6v6M20 4l-9 9M18 13v6a1.5 1.5 0 01-1.5 1.5h-11A1.5 1.5 0 014 19V7.5A1.5 1.5 0 015.5 6H11"/>"#
            }
            Icon::Move => {
                r#"<path d="M3 6.5A1.5 1.5 0 014.5 5H9l2 2.5h8.5A1.5 1.5 0 0121 9v9.5a1.5 1.5 0 01-1.5 1.5h-15A1.5 1.5 0 013 18.5z"/><path d="M9 14h6M12.5 11.5L15 14l-2.5 2.5"/>"#
            }
            Icon::MoreVertical => {
                r#"<circle cx="12" cy="5" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="12" cy="19" r="1"/>"#
            }
            Icon::ChevronUp => r#"<path d="M5 15l7-7 7 7"/>"#,
            Icon::ChevronDown => r#"<path d="M5 9l7 7 7-7"/>"#,
            Icon::PictureInPicture => {
                r#"<rect x="2.5" y="4.5" width="19" height="15" rx="2"/><rect x="11.5" y="11" width="7.5" height="6" rx="1"/>"#
            }
            Icon::Microphone => {
                r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0013 0M12 18v3"/>"#
            }
            Icon::Flash => r#"<path d="M13 3L5.5 13H12l-1 8 7.5-10H12z"/>"#,
            Icon::FlashAuto => {
                r#"<path d="M11 3L4 12.5h5.5L8.5 21l6.5-9.5H9.5z"/><path stroke-width="1.8" d="M15 21l2.8-7.5L20.6 21M15.8 19.1h4"/>"#
            }
            Icon::FlashOff => {
                r#"<path d="M10.5 6.3L13 3l-.7 5.5M15.6 11h2.9l-1.8 2.4M6.8 11.3L5.5 13H12l-1 8 2.8-3.7M3 3l18 18"/>"#
            }
            Icon::Torch => {
                r#"<path d="M12 2.5v2M6.5 3.8l1.2 1.5M17.5 3.8l-1.2 1.5M7 8h10v2l-2 2.5V20a1.5 1.5 0 01-1.5 1.5h-3A1.5 1.5 0 019 20v-7.5L7 10zM12 15v1"/>"#
            }
            Icon::Hdr => {
                r#"<path stroke-width="1.8" d="M2.5 7.5v9M7 7.5v9M2.5 12H7M10 7.5v9h1.5a3.5 4.5 0 000-9zM17.2 16.5v-9h2a2.2 2.2 0 010 4.4h-2M19.2 11.9l2 4.6"/>"#
            }
            Icon::Night => {
                r#"<path d="M18 15.5A7.5 7.5 0 118.5 6a6.4 6.4 0 009.5 9.5z"/><path fill="black" stroke="none" d="M17 3.2l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"/><circle cx="20.5" cy="10.2" r="1" fill="black" stroke="none"/>"#
            }
            Icon::Sliders => {
                r#"<path d="M5.5 4v9M5.5 17v3M12 4v2.5M12 10.5v9.5M18.5 4v8M18.5 16v4"/><circle cx="5.5" cy="15" r="2"/><circle cx="12" cy="8.5" r="2"/><circle cx="18.5" cy="14" r="2"/>"#
            }
            Icon::Level => {
                r#"<path d="M2.5 12H7M17 12h4.5M9.5 8.5a4.2 4.2 0 000 7M14.5 8.5a4.2 4.2 0 010 7"/><circle cx="12" cy="12" r="1.5" fill="black" stroke="none"/>"#
            }
            Icon::Histogram => {
                r#"<path d="M3 19h18M4.5 19c1.5 0 2-7 3.8-7s2 3 3.4 3 2.2-9 4-9 2.3 13 3.8 13"/>"#
            }
            Icon::Unlock => {
                r#"<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V7.5a4 4 0 017.7-1.5"/>"#
            }
            Icon::Raw => {
                r#"<path stroke-width="1.7" d="M2.2 16.5v-9h1.9a1.9 1.9 0 010 3.8H2.2M4.1 11.3L5.8 16.5M8.2 16.5L10.4 7.5l2.2 9M9 14.2h2.8M14.8 7.5l1.7 9 1.7-6 1.7 6 1.7-9"/>"#
            }
            Icon::Play => r#"<path d="M7.5 5.5v13l11-6.5z"/>"#,
            Icon::Stop => r#"<rect x="6" y="6" width="12" height="12" rx="2"/>"#,
            Icon::Camera => {
                r#"<path d="M3 9a2 2 0 012-2h2.5L9 4.5h6L16.5 7H19a2 2 0 012 2v9a2 2 0 01-2 2H5a2 2 0 01-2-2z"/><circle cx="12" cy="13.5" r="3.2"/>"#
            }
            Icon::Aperture => {
                r#"<circle cx="12" cy="12" r="9"/><path stroke-width="1.6" d="M15.8 12L10.7 20.8M13.9 15.3H3.8M10.1 15.3L5 6.5M8.2 12L13.3 3.2M10.1 8.7h10.1M13.9 8.7L19 17.5"/>"#
            }
        }
    }

    fn path(self) -> String {
        format!("icons/{}.svg", self.name())
    }

    /// The icon inside another SVG, `size` square at `x`, `y`, in `rgb`: for
    /// a picture that GPUI does not paint, as a drag's.
    pub fn in_svg(self, x: f32, y: f32, size: f32, rgb: u32) -> String {
        let shapes = self
            .shapes()
            .replace("\"black\"", &format!("\"#{rgb:06x}\""));
        let scale = size / 24.0;
        format!(
            r##"<g transform="translate({x} {y}) scale({scale})" fill="none" stroke="#{rgb:06x}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{shapes}</g>"##
        )
    }
}

/// `icon`, `size` lp square, in `color`. GPUI paints an svg only in its own
/// text color, never the one it sits in, so the color is not optional.
pub fn icon(icon: Icon, size: gpui::Pixels, color: gpui::Hsla) -> Svg {
    svg()
        .path(icon.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

/// Serves the icons to GPUI under `icons/`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path
            .strip_prefix("icons/")
            .and_then(|file| file.strip_suffix(".svg"))
        else {
            return Ok(None);
        };
        Ok(ALL.iter().find(|icon| icon.name() == name).map(|icon| {
            Cow::Owned(
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
                    icon.shapes()
                )
                .into_bytes(),
            )
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ALL
            .iter()
            .map(|icon| SharedString::from(icon.path()))
            .filter(|icon_path| icon_path.starts_with(path))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn all_icons_have_unique_names_and_valid_svg() {
        let mut names = HashSet::new();
        for icon in ALL {
            let name = icon.name();
            assert!(!name.is_empty(), "empty icon name for {icon:?}");
            assert!(
                name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "non-kebab icon name: {name}"
            );
            assert!(names.insert(name), "duplicate icon name: {name}");

            let bytes = Assets
                .load(&icon.path())
                .expect("asset load failed")
                .expect("icon asset missing");
            let svg = std::str::from_utf8(&bytes).expect("svg must be valid utf-8");
            assert!(svg.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24""#));
            assert!(svg.ends_with("</svg>"));

            let embedded = icon.in_svg(0.0, 0.0, 24.0, 0xabcdef);
            assert!(embedded.contains("#abcdef"));
            assert!(
                !embedded.contains("\"black\""),
                "unreplaced black color in in_svg for {icon:?}"
            );
        }

        let listed = Assets.list("icons/").expect("asset list failed");
        assert_eq!(listed.len(), ALL.len());
    }
}
