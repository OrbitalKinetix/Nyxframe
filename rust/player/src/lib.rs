//! Nyxframe's video player engine.
//!
//! Everything a player decides, in one place, shared by the website
//! (compiled to WebAssembly in `web`) and the iOS/tvOS apps (through
//! `nyxframe-core`):
//!
//! - [`m3u8`]: master and media playlists (including ones still growing
//!   while a rendition encodes).
//! - [`ts`] + [`fmp4`] + [`transmux`]: MPEG-TS segments repackaged into
//!   fragmented MP4 so a browser's Media Source Extensions can play them.
//! - [`abr`]: which quality to fetch next, from measured bandwidth and how
//!   much is buffered.
//! - [`vtt`]: scrub-preview thumbnails from the sprite sheet's WebVTT.
//! - [`chapters`]: chapters from timestamps in a video's description.
//! - [`policy`]: when to resume, when to save progress, what counts as
//!   finished.
//! - [`text`]: links and clickable timestamps in a description.
//! - [`heat`]: the replay heatmap (which parts get watched).
//! - [`moments`]: times people point at in comments, as seek-bar markers.
//! - [`clip`]: clip ranges and links.
//! - [`party`]: watch-party sync (drift correction, clock offset).
//! - [`scenes`]: scene changes found from the sprite sheet.

/// What every player shows for a video whose stored file is being replaced
/// by a smaller re-encode (the server answers its playback URLs with 423).
pub const REENCODING_MSG: &str = "This video is being re-encoded, Please play something else";
/// The HTTP status of that answer (Locked): players don't retry it.
pub const REENCODING_STATUS: u16 = 423;

pub mod abr;
pub mod chapters;
pub mod clip;
pub mod cmaf;
pub mod endcards;
pub mod fmp4;
pub mod heat;
pub mod m3u8;
pub mod moments;
pub mod music;
pub mod party;
pub mod policy;
pub mod scenes;
pub mod shower;
pub mod text;
pub mod transmux;
pub mod ts;
pub mod vtt;
