//! Gas tiles: gas lying over a frame's surface.
//!
//! Implements `matter-format.md` section 14 (gas tiles) and the scattering
//! line of section 3.3. A gas tile gives, per vertex of the surface tile
//! grid (section 10.1, [`crate::surface`]), the density of a gas at a list
//! of heights, and for the whole tile how the gas takes light out of a ray
//! (attenuation), how much of that it scatters (albedo), how it spreads
//! the scattered light (forward), and the temperature it radiates at.
//! Sheet layers (`client-compute.md` section 2.2) emit them under surface
//! keys, on the keys and grid of sheet tiles ([`crate::sheet`]). Nothing
//! here knows what the gas is.
//!
//! # Layout (sections 14.2, 14.3, and 14.6)
//!
//! An 88-byte header, then the heights (`f32` each, strictly ascending,
//! never compressed), then the block, compressed as one zstd frame or not:
//!
//! | Offset | Type | Field |
//! |---|---|---|
//! | 0 | `[u8; 4]` | magic `3GSG` |
//! | 4 | `u16` | format version, 1 |
//! | 6 | `u16` | flags: bit 0 EMPTY, bit 1 ZSTD, bit 2 ENDS (only with EMPTY) |
//! | 8 | `u64` | frame id |
//! | 16 | `u8` | face |
//! | 17 | `u8` | level |
//! | 18 | `u8` | height count `M`, [`MIN_HEIGHTS`] to [`MAX_HEIGHTS`] |
//! | 19 | `u8` | reserved, 0 |
//! | 20 | `u32` | x |
//! | 24 | `u32` | y |
//! | 28 | `u32` | reserved, 0 |
//! | 32 | `f32 x 3` | attenuation, m^2/kg per band, long to short wavelength |
//! | 44 | `f32 x 3` | albedo per band: the share of the extinction that is scattering |
//! | 56 | `f32` | forward, the `g` of the scattering law |
//! | 60 | `f32` | temperature the gas radiates at, kelvin |
//! | 64 | `u64` | `block_len` |
//! | 72 | `[u8; 16]` | reserved, 0 |
//! | 88 | `f32 x M` | heights, meters |
//!
//! The block is the density, kg/m^3, `f32` x `M` x [`VERTEX_COUNT`],
//! planar by height: for each height in header order, the vertices row
//! major, `j` outer (section 10.3). Heights are meters above the frame's
//! reference ellipsoid along its normal, as sheet tops are (section 13.1).
//! An empty tile is the 88-byte header alone with EMPTY set and every
//! field after `y` 0, and may set ENDS with the meaning of section 12.4
//! ([`encode_empty_ends`], [`ends`]).
//!
//! # Evaluation (sections 3.3, 14.3, and 14.4)
//!
//! In `f64`, with [`crate::detmath`] only, so every build gets the same
//! bits: [`density_at`] reads the density at any point of the tile,
//! [`extinction`] and [`scattering`] turn a density into per meter
//! coefficients, and [`phase`] is the scattering law.

use crate::detmath;
use crate::error::{codes, ValidationError};
use crate::key::SurfaceKey;
use crate::matter::{decompress, Compression, ZSTD_LEVEL};

pub use crate::surface::{TILE_VERTICES, VERTEX_COUNT};

/// Gas tile format version (section 14.2).
pub const VERSION: u16 = 1;

/// Magic bytes `3GSG`.
pub const MAGIC: [u8; 4] = *b"3GSG";

/// Header length, bytes. The heights follow it.
pub const HEADER_LEN: usize = 88;

/// Bytes per height.
pub const HEIGHT_LEN: usize = 4;

/// The fewest heights a tile with a block carries.
pub const MIN_HEIGHTS: usize = 2;

/// The most heights a tile carries.
pub const MAX_HEIGHTS: usize = 32;

/// Bands of attenuation and albedo, long to short wavelength.
pub const BANDS: usize = 3;

/// Flag: no gas in this tile.
pub const FLAG_EMPTY: u16 = 1;

/// Flag: the block is one zstd frame.
pub const FLAG_ZSTD: u16 = 2;

/// Flag (only with EMPTY): every tile of the layer below this one is empty
/// too (sections 14.6 and 12.4).
pub const FLAG_ENDS: u16 = 4;

/// Offset of the format version.
pub const OFFSET_VERSION: usize = 4;
/// Offset of the flags.
pub const OFFSET_FLAGS: usize = 6;
/// Offset of the frame id.
pub const OFFSET_FRAME_ID: usize = 8;
/// Offset of the face.
pub const OFFSET_FACE: usize = 16;
/// Offset of the level.
pub const OFFSET_LEVEL: usize = 17;
/// Offset of the height count.
pub const OFFSET_HEIGHT_COUNT: usize = 18;
/// Offset of the one-byte reserved field after the height count.
pub const OFFSET_RESERVED_BYTE: usize = 19;
/// Offset of `x`.
pub const OFFSET_X: usize = 20;
/// Offset of `y`.
pub const OFFSET_Y: usize = 24;
/// Offset of the four-byte reserved field after `y`.
pub const OFFSET_RESERVED_WORD: usize = 28;
/// Offset of the attenuation, three `f32`.
pub const OFFSET_ATTENUATION: usize = 32;
/// Offset of the albedo, three `f32`.
pub const OFFSET_ALBEDO: usize = 44;
/// Offset of `forward`.
pub const OFFSET_FORWARD: usize = 56;
/// Offset of the temperature.
pub const OFFSET_TEMPERATURE: usize = 60;
/// Offset of `block_len`.
pub const OFFSET_BLOCK_LEN: usize = 64;
/// Offset of the reserved bytes at the end of the header.
pub const OFFSET_RESERVED_TAIL: usize = 72;
/// Length of the reserved bytes at the end of the header.
pub const RESERVED_TAIL_LEN: usize = 16;

/// Block length, bytes, of a tile with `heights` heights (section 14.3):
/// `4 * M * 65^2`.
pub const fn block_len(heights: usize) -> usize {
    4 * heights * VERTEX_COUNT
}

/// One gas tile with a block (sections 14.2 and 14.3).
#[derive(Clone, Debug, PartialEq)]
pub struct GasTile {
    /// The tile.
    pub key: SurfaceKey,
    /// Mass attenuation coefficient per band, long to short wavelength,
    /// square meters per kilogram: extinction per meter is density times
    /// attenuation.
    pub attenuation: [f32; BANDS],
    /// Per band, the share of the extinction that is scattering, 0 to 1;
    /// the rest is absorption.
    pub albedo: [f32; BANDS],
    /// The number `g` of the scattering law (section 14.4), above -1 and
    /// below 1.
    pub forward: f32,
    /// The temperature the gas radiates at, kelvin.
    pub temperature: f32,
    /// The heights, meters above the reference ellipsoid, strictly
    /// ascending, [`MIN_HEIGHTS`] to [`MAX_HEIGHTS`] of them.
    pub heights: Vec<f32>,
    /// Density, kilograms per cubic meter, planar by height: the density at
    /// height `k` and vertex `(i, j)` is at `k * VERTEX_COUNT + i + 65 j`.
    pub density: Vec<f32>,
}

/// A decoded gas tile: a gas, or none.
#[derive(Clone, Debug, PartialEq)]
pub enum Gas {
    /// No gas in this tile (section 14.6).
    Empty {
        /// The tile.
        key: SurfaceKey,
        /// The ENDS flag: every tile of the layer below this one is empty
        /// too.
        ends: bool,
    },
    /// A gas, boxed: its density is far larger than a key.
    Tile(Box<GasTile>),
}

impl GasTile {
    /// The stored density at height index `k` and vertex `(i, j)`, `i, j`
    /// in `0 ..= 64`.
    pub fn density(&self, k: usize, i: usize, j: usize) -> f32 {
        self.density[k * VERTEX_COUNT + i + TILE_VERTICES * j]
    }
}

/// True when `bytes` start with the gas magic `3GSG`: the dispatch between
/// the kinds of tile under a surface key.
pub fn is_gas(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[0..4] == MAGIC
}

/// True when `bytes` carry the ENDS flag (section 14.6). Reads the header
/// alone (the length, the magic, and the flag bit) and is meant for bytes
/// that have been validated: then it is true exactly for a valid empty
/// tile flagged ENDS.
pub fn ends(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_LEN && is_gas(bytes) && le_u16(bytes, OFFSET_FLAGS) & FLAG_ENDS != 0
}

fn le_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn le_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}
fn le_f32(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn le_f32x3(b: &[u8], o: usize) -> [f32; 3] {
    [le_f32(b, o), le_f32(b, o + 4), le_f32(b, o + 8)]
}

struct Header {
    flags: u16,
    heights: u8,
    attenuation: [f32; BANDS],
    albedo: [f32; BANDS],
    forward: f32,
    temperature: f32,
    block_len: u64,
}

fn header(key: &SurfaceKey, h: &Header) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&h.flags.to_le_bytes());
    out.extend_from_slice(&key.frame_id.to_le_bytes());
    out.push(key.face);
    out.push(key.level);
    out.push(h.heights);
    out.push(0);
    out.extend_from_slice(&key.x.to_le_bytes());
    out.extend_from_slice(&key.y.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for v in h.attenuation.iter().chain(&h.albedo) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&h.forward.to_le_bytes());
    out.extend_from_slice(&h.temperature.to_le_bytes());
    out.extend_from_slice(&h.block_len.to_le_bytes());
    out.extend_from_slice(&[0u8; RESERVED_TAIL_LEN]);
    debug_assert_eq!(out.len(), HEADER_LEN);
    out
}

fn empty(key: &SurfaceKey, flags: u16) -> Vec<u8> {
    header(
        key,
        &Header {
            flags,
            heights: 0,
            attenuation: [0.0; BANDS],
            albedo: [0.0; BANDS],
            forward: 0.0,
            temperature: 0.0,
            block_len: 0,
        },
    )
}

/// The bytes of an empty gas tile (section 14.6): the header alone with
/// EMPTY set and every field after `y` 0.
pub fn encode_empty(key: &SurfaceKey) -> Vec<u8> {
    empty(key, FLAG_EMPTY)
}

/// The bytes of an empty gas tile flagged ENDS (section 14.6): the header
/// alone with EMPTY and ENDS set. The layer says every tile below `key` is
/// empty too.
pub fn encode_empty_ends(key: &SurfaceKey) -> Vec<u8> {
    empty(key, FLAG_EMPTY | FLAG_ENDS)
}

/// The bytes of `tile` (sections 14.2 and 14.3), the block compressed at
/// [`ZSTD_LEVEL`] or not. The header and the heights are never compressed.
///
/// # Panics
///
/// Panics if the height count is not [`MIN_HEIGHTS`] to [`MAX_HEIGHTS`] or
/// the density does not hold [`VERTEX_COUNT`] values per height. The value
/// rules of section 14.7 are not checked here: [`decode`] checks them.
pub fn encode(tile: &GasTile, compression: Compression) -> Vec<u8> {
    let m = tile.heights.len();
    assert!((MIN_HEIGHTS..=MAX_HEIGHTS).contains(&m));
    assert_eq!(tile.density.len(), m * VERTEX_COUNT);
    let len = block_len(m);
    let mut block = Vec::with_capacity(len);
    for d in &tile.density {
        block.extend_from_slice(&d.to_le_bytes());
    }
    let (flags, payload) = match compression {
        Compression::None => (0, block),
        Compression::Zstd => (
            FLAG_ZSTD,
            zstd::bulk::compress(&block, ZSTD_LEVEL).expect("zstd compresses in memory"),
        ),
    };
    let mut out = header(
        &tile.key,
        &Header {
            flags,
            heights: m as u8,
            attenuation: tile.attenuation,
            albedo: tile.albedo,
            forward: tile.forward,
            temperature: tile.temperature,
            block_len: len as u64,
        },
    );
    for h in &tile.heights {
        out.extend_from_slice(&h.to_le_bytes());
    }
    out.extend_from_slice(&payload);
    out
}

/// Checks `bytes` against `key` (section 14.7); the first failing rule.
pub fn validate(key: &SurfaceKey, bytes: &[u8]) -> Result<(), ValidationError> {
    decode(key, bytes).map(|_| ())
}

/// Decodes and validates `bytes` submitted under `key` (section 14.7):
/// length (1091), magic (1092), version (1093), reserved fields and flag
/// bits (1094), ENDS only with EMPTY (1095), key fields (1096), then the
/// EMPTY rules (1097), or the height count (1098), the attenuation (1099),
/// the albedo (1100), `forward` (1101), the temperature (1102), the heights
/// (1091 when they are cut short, then 1103), the block length and the zstd
/// frame (1104), and the densities (1105).
pub fn decode(key: &SurfaceKey, bytes: &[u8]) -> Result<Gas, ValidationError> {
    let err = |code, reason: String| Err(ValidationError::new(code, reason));
    if bytes.len() < HEADER_LEN {
        return err(
            codes::GAS_TOO_SHORT,
            format!("{} bytes, the header alone is {HEADER_LEN}", bytes.len()),
        );
    }
    if bytes[0..4] != MAGIC {
        return err(codes::GAS_BAD_MAGIC, "magic is not 3GSG".into());
    }
    let version = le_u16(bytes, OFFSET_VERSION);
    if version != VERSION {
        return err(
            codes::GAS_BAD_VERSION,
            format!("format_version: {version}, this library reads 1"),
        );
    }
    let flags = le_u16(bytes, OFFSET_FLAGS);
    if flags & !(FLAG_EMPTY | FLAG_ZSTD | FLAG_ENDS) != 0
        || bytes[OFFSET_RESERVED_BYTE] != 0
        || le_u32(bytes, OFFSET_RESERVED_WORD) != 0
        || bytes[OFFSET_RESERVED_TAIL..OFFSET_RESERVED_TAIL + RESERVED_TAIL_LEN]
            .iter()
            .any(|&b| b != 0)
    {
        return err(
            codes::GAS_RESERVED_NONZERO,
            "reserved field or flag bit set".into(),
        );
    }
    if flags & FLAG_ENDS != 0 && flags & FLAG_EMPTY == 0 {
        return err(codes::GAS_ENDS, "ENDS is set without EMPTY".into());
    }
    let found = (
        le_u64(bytes, OFFSET_FRAME_ID),
        bytes[OFFSET_FACE],
        bytes[OFFSET_LEVEL],
        le_u32(bytes, OFFSET_X),
        le_u32(bytes, OFFSET_Y),
    );
    if found != (key.frame_id, key.face, key.level, key.x, key.y) {
        return err(
            codes::GAS_KEY_MISMATCH,
            format!("header names {found:?}, the key is {key}"),
        );
    }
    let m = usize::from(bytes[OFFSET_HEIGHT_COUNT]);
    if flags & FLAG_EMPTY != 0 {
        if flags & FLAG_ZSTD != 0
            || bytes[OFFSET_RESERVED_WORD..HEADER_LEN]
                .iter()
                .any(|&b| b != 0)
            || m != 0
            || bytes.len() != HEADER_LEN
        {
            return err(
                codes::GAS_EMPTY_INVALID,
                "an empty gas tile has no ZSTD flag, no heights, every field after y 0, \
                 and nothing after the header"
                    .into(),
            );
        }
        return Ok(Gas::Empty {
            key: *key,
            ends: flags & FLAG_ENDS != 0,
        });
    }
    if !(MIN_HEIGHTS..=MAX_HEIGHTS).contains(&m) {
        return err(
            codes::GAS_HEIGHT_COUNT,
            format!("{m} heights, {MIN_HEIGHTS} to {MAX_HEIGHTS}"),
        );
    }
    let attenuation = le_f32x3(bytes, OFFSET_ATTENUATION);
    if let Some(b) = attenuation
        .iter()
        .position(|&a| !(a.is_finite() && a >= 0.0))
    {
        return err(
            codes::GAS_ATTENUATION,
            format!("attenuation in band {b} is {} m^2/kg", attenuation[b]),
        );
    }
    let albedo = le_f32x3(bytes, OFFSET_ALBEDO);
    if let Some(b) = albedo.iter().position(|&a| !(0.0..=1.0).contains(&a)) {
        return err(
            codes::GAS_ALBEDO,
            format!("albedo in band {b} is {}", albedo[b]),
        );
    }
    let forward = le_f32(bytes, OFFSET_FORWARD);
    if !(forward > -1.0 && forward < 1.0) {
        return err(codes::GAS_FORWARD, format!("forward is {forward}"));
    }
    let temperature = le_f32(bytes, OFFSET_TEMPERATURE);
    if !(temperature.is_finite() && temperature >= 0.0) {
        return err(
            codes::GAS_TEMPERATURE,
            format!("temperature is {temperature} K"),
        );
    }
    let heights_end = HEADER_LEN + HEIGHT_LEN * m;
    if bytes.len() < heights_end {
        return err(
            codes::GAS_TOO_SHORT,
            format!(
                "{} bytes, the header and {m} heights are {heights_end}",
                bytes.len()
            ),
        );
    }
    let heights: Vec<f32> = (0..m)
        .map(|k| le_f32(bytes, HEADER_LEN + HEIGHT_LEN * k))
        .collect();
    if let Some(k) = heights.iter().position(|h| !h.is_finite()) {
        return err(
            codes::GAS_HEIGHTS,
            format!("height {k} is {} m", heights[k]),
        );
    }
    if let Some(k) = heights.windows(2).position(|w| w[1] <= w[0]) {
        return err(
            codes::GAS_HEIGHTS,
            format!(
                "height {} is {} m, not above height {k}, {} m",
                k + 1,
                heights[k + 1],
                heights[k]
            ),
        );
    }
    let len = block_len(m);
    let declared = le_u64(bytes, OFFSET_BLOCK_LEN);
    if declared != len as u64 {
        return err(
            codes::GAS_BLOCK_LENGTH,
            format!("block_len {declared}, the block with {m} heights is {len}"),
        );
    }
    let payload = &bytes[heights_end..];
    let block = if flags & FLAG_ZSTD != 0 {
        decompress(payload, len)
            .map_err(|e| ValidationError::new(codes::GAS_BLOCK_LENGTH, e.reason))?
    } else {
        if payload.len() != len {
            return err(
                codes::GAS_BLOCK_LENGTH,
                format!(
                    "{} bytes after the heights, the block is {len}",
                    payload.len()
                ),
            );
        }
        payload.to_vec()
    };
    let density: Vec<f32> = block
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect();
    if let Some(n) = density.iter().position(|&d| !(d.is_finite() && d >= 0.0)) {
        return err(
            codes::GAS_DENSITY,
            format!(
                "density at height {} vertex {} is {} kg/m^3",
                n / VERTEX_COUNT,
                n % VERTEX_COUNT,
                density[n]
            ),
        );
    }
    Ok(Gas::Tile(Box::new(GasTile {
        key: *key,
        attenuation,
        albedo,
        forward,
        temperature,
        heights,
        density,
    })))
}

// Evaluation (sections 3.3, 14.3, and 14.4).

/// The density at height index `k`, bilinear in `i` and `j` between the
/// four vertices around the place.
fn bilinear(tile: &GasTile, k: usize, i0: usize, j0: usize, fi: f64, fj: f64) -> f64 {
    let d = |i: usize, j: usize| f64::from(tile.density(k, i, j));
    let low = d(i0, j0) * (1.0 - fi) + d(i0 + 1, j0) * fi;
    let high = d(i0, j0 + 1) * (1.0 - fi) + d(i0 + 1, j0 + 1) * fi;
    low * (1.0 - fj) + high * fj
}

/// The cell `i0` in `0 ..= 63` and the fraction in it of the coordinate
/// `x`, held to 0 to 64.
fn cell(x: f64) -> (usize, f64) {
    let last = (TILE_VERTICES - 1) as f64;
    let x = x.clamp(0.0, last);
    let i0 = (x as usize).min(TILE_VERTICES - 2);
    (i0, x - i0 as f64)
}

/// The density, kg/m^3, at the place `(i, j)` of the tile (real numbers in
/// 0 to 64, held to that range) and `height` meters above the reference
/// ellipsoid, by the rule of section 14.3.
///
/// At each stored height the density is bilinear in `i` and `j` between
/// the four vertices around the place. Between two stored heights
/// `h_a < h_b` with densities `d_a` and `d_b` there it is
/// `d_a (d_b / d_a)^((h - h_a) / (h_b - h_a))` when both are above 0, and
/// the straight line between them when either is 0. Below the first height
/// it is the first value, above the last height it is 0. Whether solid or
/// fluid matter fills the point is not this tile's to say.
pub fn density_at(tile: &GasTile, i: f64, j: f64, height: f64) -> f64 {
    let (i0, fi) = cell(i);
    let (j0, fj) = cell(j);
    let h = |k: usize| f64::from(tile.heights[k]);
    let last = tile.heights.len() - 1;
    if height > h(last) {
        return 0.0;
    }
    if height <= h(0) {
        return bilinear(tile, 0, i0, j0, fi, fj);
    }
    // The first stored height above `height`, so a point at a stored height
    // reads that height's values exactly.
    let Some(b) = (1..=last).find(|&k| height < h(k)) else {
        return bilinear(tile, last, i0, j0, fi, fj);
    };
    let a = b - 1;
    let (d_a, d_b) = (
        bilinear(tile, a, i0, j0, fi, fj),
        bilinear(tile, b, i0, j0, fi, fj),
    );
    let t = (height - h(a)) / (h(b) - h(a));
    if d_a > 0.0 && d_b > 0.0 {
        d_a * detmath::exp(t * detmath::ln(d_b / d_a))
    } else {
        d_a + (d_b - d_a) * t
    }
}

/// Extinction per meter in each band of the tile's gas at `density`
/// kg/m^3: `density * attenuation` (section 3.3).
pub fn extinction(tile: &GasTile, density: f64) -> [f64; BANDS] {
    tile.attenuation.map(|a| density * f64::from(a))
}

/// Scattering per meter in each band of the tile's gas at `density`
/// kg/m^3: the share `albedo` of [`extinction`] (section 3.3). The rest is
/// absorption.
pub fn scattering(tile: &GasTile, density: f64) -> [f64; BANDS] {
    let e = extinction(tile, density);
    [0, 1, 2].map(|b| f64::from(tile.albedo[b]) * e[b])
}

/// The scattering law of section 14.4, per steradian: the share of
/// scattered light sent into a direction turned by the angle whose cosine
/// is `cos_theta`, for the forward number `g` (above -1 and below 1):
///
/// `(3 / (8 pi)) (1 - g^2) (1 + cos^2) / ((2 + g^2) (1 + g^2 - 2 g cos)^(3/2))`.
///
/// It integrates to 1 over all directions. At `g = 0` it is
/// `(3 / (16 pi)) (1 + cos^2)`.
pub fn phase(g: f64, cos_theta: f64) -> f64 {
    let g2 = g * g;
    let c = cos_theta;
    let base = 1.0 + g2 - 2.0 * g * c;
    3.0 / (8.0 * core::f64::consts::PI) * (1.0 - g2) * (1.0 + c * c)
        / ((2.0 + g2) * (base * base.sqrt()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f64::consts::PI;

    fn key() -> SurfaceKey {
        SurfaceKey::new(9, 4, 2, 1, 3).unwrap()
    }

    /// A tile of made-up values: `m` heights from 50 m in steps of 700 m,
    /// densities that fall with height and vary over the vertices, 0 at
    /// height index 1 where `zero_at_1` is set.
    fn tile(m: usize, zero_at_1: bool) -> GasTile {
        let heights = (0..m).map(|k| 50.0 + 700.0 * k as f32).collect();
        let mut density = Vec::with_capacity(m * VERTEX_COUNT);
        for k in 0..m {
            for n in 0..VERTEX_COUNT {
                let (i, j) = (n % TILE_VERTICES, n / TILE_VERTICES);
                let d = if zero_at_1 && k == 1 {
                    0.0
                } else {
                    (2.5 + 0.01 * i as f32 + 0.02 * j as f32) * 0.5f32.powi(k as i32)
                };
                density.push(d);
            }
        }
        GasTile {
            key: key(),
            attenuation: [0.125, 0.25, 0.5],
            albedo: [0.75, 0.875, 1.0],
            forward: 0.375,
            temperature: 210.5,
            heights,
            density,
        }
    }

    #[test]
    fn round_trips() {
        for m in [2, 5, 32] {
            for c in [Compression::None, Compression::Zstd] {
                let t = tile(m, m == 5);
                let b = encode(&t, c);
                assert!(is_gas(&b));
                assert!(!ends(&b));
                assert_eq!(decode(&key(), &b), Ok(Gas::Tile(Box::new(t.clone()))));
                // The header and the heights are never compressed.
                assert_eq!(
                    le_u16(&b, OFFSET_FLAGS) & FLAG_ZSTD != 0,
                    c == Compression::Zstd
                );
                for k in 0..m {
                    assert_eq!(le_f32(&b, HEADER_LEN + 4 * k), t.heights[k]);
                }
                assert_eq!(le_u64(&b, OFFSET_BLOCK_LEN), block_len(m) as u64);
            }
        }
        let raw = encode(&tile(2, false), Compression::None);
        assert_eq!(raw.len(), HEADER_LEN + 8 + block_len(2));
    }

    #[test]
    fn empty_tiles() {
        let e = encode_empty(&key());
        assert_eq!(e.len(), HEADER_LEN);
        assert_eq!(
            decode(&key(), &e),
            Ok(Gas::Empty {
                key: key(),
                ends: false
            })
        );
        assert!(!ends(&e));
        let x = encode_empty_ends(&key());
        assert_eq!(
            decode(&key(), &x),
            Ok(Gas::Empty {
                key: key(),
                ends: true
            })
        );
        assert!(ends(&x));
        assert!(!ends(&x[..HEADER_LEN - 1]));
    }

    #[test]
    fn rules() {
        let raw = encode(&tile(3, false), Compression::None);
        let zstd = encode(&tile(3, false), Compression::Zstd);
        let empty = encode_empty(&key());
        let code = |b: &[u8]| decode(&key(), b).unwrap_err().code;
        let with = |from: &[u8], f: &dyn Fn(&mut Vec<u8>)| {
            let mut b = from.to_vec();
            f(&mut b);
            code(&b)
        };
        let put =
            |b: &mut Vec<u8>, at: usize, v: f32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        assert_eq!(code(&empty[..HEADER_LEN - 1]), codes::GAS_TOO_SHORT);
        assert_eq!(code(&raw[..HEADER_LEN + 4]), codes::GAS_TOO_SHORT);
        assert_eq!(with(&raw, &|b| b[0] = b'4'), codes::GAS_BAD_MAGIC);
        assert_eq!(with(&raw, &|b| b[4] = 2), codes::GAS_BAD_VERSION);
        assert_eq!(with(&raw, &|b| b[6] |= 8), codes::GAS_RESERVED_NONZERO);
        assert_eq!(with(&raw, &|b| b[19] = 1), codes::GAS_RESERVED_NONZERO);
        assert_eq!(with(&raw, &|b| b[29] = 1), codes::GAS_RESERVED_NONZERO);
        assert_eq!(with(&raw, &|b| b[87] = 1), codes::GAS_RESERVED_NONZERO);
        assert_eq!(with(&raw, &|b| b[6] |= 4), codes::GAS_ENDS);
        assert_eq!(with(&raw, &|b| b[8] = 1), codes::GAS_KEY_MISMATCH);
        assert_eq!(with(&empty, &|b| b[24] = 9), codes::GAS_KEY_MISMATCH);
        assert_eq!(with(&empty, &|b| b.push(0)), codes::GAS_EMPTY_INVALID);
        assert_eq!(with(&empty, &|b| b[6] |= 2), codes::GAS_EMPTY_INVALID);
        assert_eq!(with(&empty, &|b| b[18] = 2), codes::GAS_EMPTY_INVALID);
        assert_eq!(with(&empty, &|b| put(b, 56, 0.5)), codes::GAS_EMPTY_INVALID);
        assert_eq!(with(&empty, &|b| b[64] = 1), codes::GAS_EMPTY_INVALID);
        assert_eq!(with(&raw, &|b| b[18] = 1), codes::GAS_HEIGHT_COUNT);
        assert_eq!(with(&raw, &|b| b[18] = 33), codes::GAS_HEIGHT_COUNT);
        assert_eq!(with(&raw, &|b| put(b, 36, -0.5)), codes::GAS_ATTENUATION);
        assert_eq!(
            with(&raw, &|b| put(b, 40, f32::INFINITY)),
            codes::GAS_ATTENUATION
        );
        assert_eq!(with(&raw, &|b| put(b, 44, 1.5)), codes::GAS_ALBEDO);
        assert_eq!(with(&raw, &|b| put(b, 52, f32::NAN)), codes::GAS_ALBEDO);
        assert_eq!(with(&raw, &|b| put(b, 56, 1.0)), codes::GAS_FORWARD);
        assert_eq!(with(&raw, &|b| put(b, 56, -1.0)), codes::GAS_FORWARD);
        assert_eq!(with(&raw, &|b| put(b, 56, f32::NAN)), codes::GAS_FORWARD);
        assert_eq!(with(&raw, &|b| put(b, 60, -0.5)), codes::GAS_TEMPERATURE);
        assert_eq!(with(&raw, &|b| put(b, 88, f32::NAN)), codes::GAS_HEIGHTS);
        assert_eq!(with(&raw, &|b| put(b, 92, 50.0)), codes::GAS_HEIGHTS);
        assert_eq!(with(&zstd, &|b| put(b, 88, 1e6)), codes::GAS_HEIGHTS);
        assert_eq!(with(&raw, &|b| b[64] ^= 1), codes::GAS_BLOCK_LENGTH);
        assert_eq!(
            with(&raw, &|b| {
                b.pop();
            }),
            codes::GAS_BLOCK_LENGTH
        );
        assert_eq!(
            with(&zstd, &|b| {
                b.truncate(b.len() - 3);
            }),
            codes::GAS_BLOCK_LENGTH
        );
        assert_eq!(with(&raw, &|b| put(b, 100, -1.0)), codes::GAS_DENSITY);
        let at = raw.len() - 4;
        assert_eq!(with(&raw, &|b| put(b, at, f32::NAN)), codes::GAS_DENSITY);
    }

    /// The rule of section 14.3 worked out with the platform `exp` and `ln`,
    /// for comparison only.
    fn reference(t: &GasTile, i: f64, j: f64, h: f64) -> f64 {
        let (i0, j0) = (i.floor().min(63.0), j.floor().min(63.0));
        let (fi, fj) = (i - i0, j - j0);
        let (i0, j0) = (i0 as usize, j0 as usize);
        let at = |k: usize| {
            let d = |a: usize, b: usize| f64::from(t.density(k, a, b));
            (1.0 - fi) * (1.0 - fj) * d(i0, j0)
                + fi * (1.0 - fj) * d(i0 + 1, j0)
                + (1.0 - fi) * fj * d(i0, j0 + 1)
                + fi * fj * d(i0 + 1, j0 + 1)
        };
        let hs: Vec<f64> = t.heights.iter().map(|&x| f64::from(x)).collect();
        if h > hs[hs.len() - 1] {
            return 0.0;
        }
        if h <= hs[0] {
            return at(0);
        }
        let b = hs.iter().position(|&x| h <= x).unwrap();
        let (da, db) = (at(b - 1), at(b));
        let s = (h - hs[b - 1]) / (hs[b] - hs[b - 1]);
        if da > 0.0 && db > 0.0 {
            da * (db / da).powf(s)
        } else {
            da + (db - da) * s
        }
    }

    #[test]
    fn density_follows_the_rule() {
        let t = tile(4, true);
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-13 * b.abs().max(1e-300);
        // At a vertex and a stored height: the stored value.
        for k in 0..4 {
            let h = f64::from(t.heights[k]);
            assert_eq!(density_at(&t, 7.0, 11.0, h), f64::from(t.density(k, 7, 11)));
        }
        assert_eq!(
            density_at(&t, 64.0, 64.0, 50.0),
            f64::from(t.density(0, 64, 64))
        );
        // Below the first height, the first value; above the last, nothing.
        assert_eq!(
            density_at(&t, 3.0, 4.0, -900.0),
            f64::from(t.density(0, 3, 4))
        );
        assert_eq!(density_at(&t, 3.0, 4.0, 2150.0001), 0.0);
        // The exponential: halfway between two heights whose values are in
        // the ratio 1 to 2 the density is the first times sqrt(2).
        let mid = density_at(&t, 3.0, 4.0, 1800.0);
        let (d2, d3) = (f64::from(t.density(2, 3, 4)), f64::from(t.density(3, 3, 4)));
        assert!(close(mid, d2 * (d3 / d2).sqrt()));
        // The straight line beside a height with no gas.
        let line = density_at(&t, 3.0, 4.0, 50.0 + 700.0 * 0.25);
        let d0 = f64::from(t.density(0, 3, 4));
        assert!(close(line, 0.75 * d0));
        // Everywhere: the rule worked out independently.
        for n in 0..500 {
            let i = (n as f64 * 0.731) % 64.0;
            let j = (n as f64 * 1.379) % 64.0;
            let h = -100.0 + (n as f64 * 13.7) % 2400.0;
            assert!(
                close(density_at(&t, i, j, h), reference(&t, i, j, h)),
                "{i} {j} {h}"
            );
        }
    }

    #[test]
    fn extinction_and_scattering() {
        let t = tile(2, false);
        assert_eq!(extinction(&t, 2.0), [0.25, 0.5, 1.0]);
        assert_eq!(scattering(&t, 2.0), [0.1875, 0.4375, 1.0]);
        assert_eq!(extinction(&t, 0.0), [0.0; 3]);
    }

    /// The integral of the law over all directions, by Simpson's rule in
    /// `cos theta` (the azimuth gives `2 pi`).
    fn integral(g: f64) -> f64 {
        let n = 200_000;
        let step = 2.0 / n as f64;
        let mut sum = phase(g, -1.0) + phase(g, 1.0);
        for k in 1..n {
            let c = -1.0 + step * k as f64;
            sum += if k % 2 == 1 { 4.0 } else { 2.0 } * phase(g, c);
        }
        2.0 * PI * sum * step / 3.0
    }

    #[test]
    fn phase_integrates_to_one() {
        for g in [-0.9, -0.5, 0.0, 0.25, 0.5, 0.75, 0.9] {
            assert!((integral(g) - 1.0).abs() < 1e-9, "g = {g}: {}", integral(g));
        }
    }

    #[test]
    fn phase_at_zero_forward() {
        for c in [-1.0, -0.5, 0.0, 0.3, 1.0] {
            let want = 3.0 / (16.0 * PI) * (1.0 + c * c);
            assert!((phase(0.0, c) - want).abs() <= 1e-16, "{c}");
        }
        // Toward 1 most of the light goes forward.
        assert!(phase(0.9, 1.0) > 100.0 * phase(0.9, -1.0));
    }
}
