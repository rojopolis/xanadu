//! Xanadu's controls and system helpers, sharing the playback sources and the scope's
//! state files:
//!
//!     xanadu-deck     Stream Deck: album art, transport and volume keys, the scope-mode key
//!     xanadu-knob     the knob: volume, clicks for playback, hold for the scope's menu
//!     xanadu-update   installs new releases from GitHub through RAUC
//!     xanadu-splash   the LOADING boot splash on the console framebuffer
//!     xanadu-wifi     Wi-Fi setup: a hotspot with a setup page when offline, and the menu's backend

pub mod sources;
pub mod state;
