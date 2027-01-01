//! Cerno's window. The `cerno` binary starts it.

pub mod app;
pub mod apply_dialog;
mod away;
pub mod border_mode;
pub mod border_preview;
pub mod browse;
pub mod bursts;
pub mod caption;
mod changes;
pub mod clear_dialog;
pub mod clipboard;
pub mod clipped;
pub mod compare;
pub mod copy_image;
pub mod crash_warning;
pub mod crop;
pub mod crop_box;
pub mod crop_mode;
pub mod default_app;
pub mod details;
mod dialog;
pub mod export_dialog;
pub mod export_run;
pub mod filter_list;
pub mod flash;
pub mod focus;
mod generations;
pub mod installing;
pub mod key_list;
pub mod last_photos;
pub mod list;
mod logo;
pub mod look;
pub mod mark_keys;
pub mod marks;
#[cfg(target_os = "macos")]
pub mod menu;
pub mod notice;
#[cfg(test)]
#[path = "../tests/one_device/mod.rs"]
mod one_device;
pub mod other_apps;
pub mod overlay;
pub mod photo_menu;
mod photo_notes;
pub mod picture;
pub mod plan;
pub mod quit;
pub mod run;
pub mod selection;
pub mod settings_dialog;
pub mod show;
pub mod slots;
pub mod system_info;
pub mod task;
pub mod thumbs;
pub mod tools;
pub mod update;
pub mod update_dialog;
pub mod updated;
#[cfg(test)]
#[path = "../tests/waits/mod.rs"]
mod waits;
pub mod window_fit;
pub mod zoom;
mod zoom_level;
