//! The shell's icons: SVG path data on the toolkit's 16 px grid, stroked by `Painter::icon`.
//! Copied from the approved mockups (`docs/mockups/icons.css`), which take them from the
//! toolkit's `glyph.rs` or draw them on the same grid; the comment says which.

/// invented
pub const MAIL: &str = "M2.5 3.5h11a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM1.8 4.3L8 9l6.2-4.7";
/// invented
pub const CALENDAR: &str = "M2.5 3.5h11a.5 .5 0 0 1 .5 .5v9a.5 .5 0 0 1-.5 .5h-11a.5 .5 0 0 1-.5-.5V4a.5 .5 0 0 1 .5-.5zM2 6.5h12M5 2v3M11 2v3M4.5 9h1M7.5 9h1M10.5 9h1M4.5 11.5h1M7.5 11.5h1";
/// invented
pub const CONTACTS: &str = "M3.5 1.5h9a.5 .5 0 0 1 .5 .5v12a.5 .5 0 0 1-.5 .5h-9a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5zM6.3 6.3a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0-3.4 0zM5 11.5c.4-1.5 1.5-2.3 3-2.3s2.6 .8 3 2.3M1.5 4h1.5M1.5 8h1.5M1.5 12h1.5";
/// toolkit glyph.rs
pub const FOLDER: &str = "M1.5 4a1 1 0 0 1 1-1h3.2l1.5 1.5h6.3a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z";
/// invented
pub const BELL: &str = "M4 11V7.5a4 4 0 0 1 8 0V11l1.2 1.5H2.8zM6.5 14h3";
/// examples/purge_mockup.rs
pub const GEAR: &str = "M5.8 8a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0zM8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4";
/// invented
pub const INBOX: &str = "M2 9.5l1.8-6a.6 .6 0 0 1 .6-.5h7.2a.6 .6 0 0 1 .6 .5L14 9.5V13a.5 .5 0 0 1-.5 .5h-11A.5 .5 0 0 1 2 13zM2 9.5h3.5l1 1.8h3l1-1.8H14";
/// invented
pub const STAR: &str = "M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z";
/// invented
pub const DRAFT: &str = "M8 14.5H4a.5 .5 0 0 1-.5-.5V2a.5 .5 0 0 1 .5-.5h5L12.5 5v1.5M9 1.5V5h3.5M8.5 14l.4-1.7 3.6-3.6 1.3 1.3-3.6 3.6z";
/// invented
pub const SENT: &str = "M2 2.5l12 5.5-12 5.5 2-5.5zM4 8h5";
/// invented
pub const SEND: &str = "M2 2.5l12 5.5-12 5.5 2-5.5zM4 8h5";
/// invented
pub const CLOCK: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM8 4.5V8l2.5 1.5";
/// invented
pub const ARCHIVE: &str = "M2 3h12v3H2zM3 6v7h10V6M6.5 8.5h3";
/// invented
pub const SPAM: &str = "M8 1.8l5.2 1.9v4c0 3.2-2.2 5.5-5.2 6.6-3-1.1-5.2-3.4-5.2-6.6v-4zM6 6l4 4M10 6l-4 4";
/// toolkit glyph.rs
pub const DELETE: &str = "M2.5 4h11M6 4V2.5a.5 .5 0 0 1 .5-.5h3a.5 .5 0 0 1 .5 .5V4M4 4l.6 9.4a.6 .6 0 0 0 .6 .6h5.6a.6 .6 0 0 0 .6-.6L12 4M6.7 6.6v4.8M9.3 6.6v4.8";
/// toolkit glyph.rs
pub const EDIT: &str = "M2.5 13.5l.700-3 7.5-7.5a1.3 1.3 0 0 1 1.8 0l.5 .5a1.3 1.3 0 0 1 0 1.800L5.5 12.800zM9.7 4l2.3 2.3";
/// toolkit glyph.rs
pub const PLUS: &str = "M3 8h10M8 3v10";
/// toolkit glyph.rs
pub const SEARCH: &str = "M2.5 7a4.5 4.5 0 1 0 9 0a4.5 4.5 0 1 0-9 0zM10.3 10.3L14 14";
/// toolkit glyph.rs
pub const SIDEBAR: &str = "M2 2.5h12a.5 .5 0 0 1 .5 .5v10a.5 .5 0 0 1-.5 .5H2a.5 .5 0 0 1-.5-.5V3a.5 .5 0 0 1 .5-.5zM5.5 2.5v11";
/// invented
pub const CHEV_DOUBLE: &str = "M8.5 3.5L4 8l4.5 4.5M12.5 3.5L8 8l4.5 4.5";
/// invented
pub const CHEV_LEFT: &str = "M10.2 3.5L5.7 8l4.5 4.5";
/// invented
pub const PEOPLE: &str = "M3.5 5.5a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0zM1.5 13.5c.3-2.4 2-3.8 4.2-3.8s3.9 1.4 4.2 3.8M10 3.6a2 2 0 1 1 .8 3.8M11.8 9.9c1.6 .4 2.6 1.7 2.7 3.6";
/// examples/purge_mockup.rs
pub const USER: &str = "M5.5 5.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0zM3 14c.4-2.7 2.4-4.2 5-4.2s4.6 1.5 5 4.2";
/// invented
pub const SIGN_OUT: &str = "M6.5 2.5h-3a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h3M10.5 5l3 3-3 3M13.5 8H6";
/// toolkit glyph.rs
pub const CHECK: &str = "M3 8.5l3.2 3.2L13 5";
/// toolkit glyph.rs
pub const MORE: &str = "M3.075 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0zM7.575 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0zM12.075 8a.425 .425 0 1 0 .85 0a.425 .425 0 1 0-.85 0z";
/// toolkit glyph.rs
pub const RELOAD: &str = "M11.9 4.1A5.5 5.5 0 1 0 13.5 8M12.5 1.5v3h-3";
/// invented
pub const TAG: &str = "M2 2.5v5l6.5 6.5 5-5L7 2.5zM4.6 5a.5 .5 0 1 0 1 0a.5 .5 0 1 0-1 0z";
/// examples/purge_mockup.rs
pub const SHIELD: &str = "M8 1.8l5.2 1.9v4c0 3.2-2.2 5.5-5.2 6.6-3-1.1-5.2-3.4-5.2-6.6v-4z";
