//! Audiokern des Soundboards. Ohne Plattformabhängigkeiten, dadurch vollständig testbar.
pub mod biquad;
pub mod broadcast;
pub mod calib;
pub mod decode;
pub mod denoise;
pub mod echo;
pub mod dynamics;
pub mod fx;
pub mod link;
pub mod loudness;
pub mod mixer;
pub mod pitch;
pub mod resample;
pub mod reverb;
pub mod stream;

/// Interne Abtastrate. Alle Geräte werden darauf umgerechnet.
pub const FS: f32 = 48_000.0;
pub const RATE: u32 = 48_000;
/// Ziel-Lautheit aller Quellen.
pub const TARGET_LUFS: f32 = -18.0;

#[inline]
pub fn db_to_lin(db: f32) -> f32 { (db * 0.115_129_25).exp() }
#[inline]
pub fn lin_to_db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }
