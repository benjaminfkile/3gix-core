//! Sheet tiles: matter lying over a frame's base surface.
//!
//! Implements `matter-format.md` section 13 (sheet tiles). A sheet tile
//! gives, on the keys and vertex grid of surface tiles (section 10.1,
//! [`crate::surface`]), the top of a layer of matter that lies over the
//! frame's base surface, how much of each vertex it covers, how it looks,
//! and the rhythms that move its top. The sheet's thickness at a vertex is
//! its top less the base surface's height there. Sheet layers
//! (`client-compute.md` section 2.2) emit them under surface keys. Nothing
//! here knows what the matter is.
//!
//! # Layout (sections 13.2 to 13.5)
//!
//! A 56-byte header (magic `3GSH`, version 1, flags EMPTY and ZSTD, the
//! tile's key fields, the state, the rhythm count, the density, the
//! refractive index, `block_len`), then the rhythm rates (`f64` each, never
//! compressed), then the block, compressed as one zstd frame or not:
//!
//! | Channel | Type | Count |
//! |---|---|---|
//! | top | `f32` | [`TOP_SIDE`] squared, with the border ring |
//! | parent top | `f32` | [`PARENT_TOP_SIDE`] squared, with the border ring |
//! | presence | `u8` | [`VERTEX_COUNT`] |
//! | parent presence | `u8` | [`PARENT_COUNT`] |
//! | albedo | `u8 x 3` | [`VERTEX_COUNT`], long to short wavelength |
//! | clarity | `u8` | [`VERTEX_COUNT`] |
//! | roughness | `u8` | [`VERTEX_COUNT`] |
//! | radiating temperature | `f32` | [`VERTEX_COUNT`] |
//! | rhythm terms | `f32 x 2` | [`VERTEX_COUNT`] per rhythm, rhythm outer |
//! | parent rhythm terms | `f32 x 2` | [`PARENT_COUNT`] per rhythm, rhythm outer |
//!
//! Tops are meters above the frame's reference ellipsoid along its normal,
//! as surface heights are (section 10.1). Every `u8` is read as
//! `value / 255`. A rhythm `k` with rate `w_k` (radians per second) and
//! terms `(c_k, s_k)` at a vertex moves the top there by
//! `c_k cos(w_k t) + s_k sin(w_k t)` meters at universe time `t`. The parent
//! values are the parent tile's at this tile's even vertices, at level 0 the
//! tile's own. An empty tile is the header alone with EMPTY set.

use crate::error::{codes, ValidationError};
use crate::key::SurfaceKey;
use crate::matter::{decompress, Compression, ZSTD_LEVEL};

pub use crate::overlay::{PARENT_COUNT, PARENT_VERTICES};
pub use crate::surface::{TILE_VERTICES, VERTEX_COUNT};

/// Tops per side including the one-vertex border ring, vertices `-1` to
/// `65` (as surface heights, section 10.3).
pub const TOP_SIDE: usize = crate::surface::HEIGHT_SIDE;

/// Parent tops per side: the tile's even vertices `(2k, 2m)`, `k, m` in
/// `-1` to `33`, with the border ring (as parent heights, section 10.3).
pub const PARENT_TOP_SIDE: usize = crate::surface::PARENT_SIDE;

/// Tops per tile.
pub const TOP_COUNT: usize = TOP_SIDE * TOP_SIDE;

/// Parent tops per tile.
pub const PARENT_TOP_COUNT: usize = PARENT_TOP_SIDE * PARENT_TOP_SIDE;

/// The most rhythms a tile carries.
pub const MAX_RHYTHMS: usize = 16;

/// Sheet tile format version.
pub const VERSION: u16 = 1;

/// Magic bytes `3GSH`.
pub const MAGIC: [u8; 4] = *b"3GSH";

/// Header length, bytes. The rhythm rates follow it.
pub const HEADER_LEN: usize = 56;

/// Bytes per rhythm rate.
pub const RATE_LEN: usize = 8;

/// Flag: no sheet in this tile.
pub const FLAG_EMPTY: u16 = 1;

/// Flag: the block is one zstd frame.
pub const FLAG_ZSTD: u16 = 2;

/// Block length without rhythms, bytes (section 13.3).
pub const BLOCK_FIXED_LEN: usize =
    4 * TOP_COUNT + 4 * PARENT_TOP_COUNT + PARENT_COUNT + 6 * VERTEX_COUNT + 4 * VERTEX_COUNT;

/// Block bytes each rhythm adds: its terms and its parent terms.
pub const RHYTHM_BLOCK_LEN: usize = 8 * VERTEX_COUNT + 8 * PARENT_COUNT;

/// Block length, bytes, of a tile with `rhythms` rhythms (section 13.3).
pub const fn block_len(rhythms: usize) -> usize {
    BLOCK_FIXED_LEN + rhythms * RHYTHM_BLOCK_LEN
}

/// The state of a sheet's matter (section 13.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Holds its shape: byte 0.
    Solid,
    /// Flows: byte 1.
    Fluid,
}

impl State {
    /// The stored byte.
    pub fn byte(self) -> u8 {
        match self {
            State::Solid => 0,
            State::Fluid => 1,
        }
    }

    /// The state of a stored byte, `None` for any other value.
    pub fn from_byte(b: u8) -> Option<State> {
        match b {
            0 => Some(State::Solid),
            1 => Some(State::Fluid),
            _ => None,
        }
    }
}

/// One sheet tile with a block (sections 13.2 and 13.3). Vertex lists are
/// row major, `j` outer.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetTile {
    /// The tile.
    pub key: SurfaceKey,
    /// Solid or fluid.
    pub state: State,
    /// Density of the sheet's matter, kilograms per cubic meter.
    pub density: f64,
    /// Refractive index of the sheet's matter, at least 1.
    pub refractive_index: f64,
    /// Angular rate of each rhythm, radians per second, at most
    /// [`MAX_RHYTHMS`].
    pub rhythm_rates: Vec<f64>,
    /// The top, meters above the reference ellipsoid, at vertices `(i, j)`
    /// for `i, j` in `-1 ..= 65`: [`TOP_COUNT`] values.
    pub top: Vec<f32>,
    /// The parent's top at this tile's even vertices `(2k, 2m)`, `k, m` in
    /// `-1 ..= 33` (at level 0 the tile's own): [`PARENT_TOP_COUNT`] values.
    pub parent_top: Vec<f32>,
    /// Presence per vertex, `value / 255`; 0 means no sheet at that vertex.
    pub presence: Vec<u8>,
    /// The parent's presence at this tile's even vertices `(2k, 2m)`,
    /// `k, m` in 0 to 32: [`PARENT_COUNT`] values.
    pub parent_presence: Vec<u8>,
    /// Albedo of the top per vertex in three bands, long to short
    /// wavelength.
    pub albedo: Vec<[u8; 3]>,
    /// Clarity per vertex, `value / 255`: how much light passes through the
    /// sheet's matter.
    pub clarity: Vec<u8>,
    /// Roughness of the top per vertex.
    pub roughness: Vec<u8>,
    /// Radiating temperature per vertex, kelvin.
    pub temperature: Vec<f32>,
    /// Per rhythm, the terms `(c, s)` at every vertex, meters:
    /// `rhythm_rates.len()` lists of [`VERTEX_COUNT`].
    pub rhythm_terms: Vec<Vec<[f32; 2]>>,
    /// Per rhythm, the parent's terms at this tile's even vertices:
    /// `rhythm_rates.len()` lists of [`PARENT_COUNT`].
    pub parent_rhythm_terms: Vec<Vec<[f32; 2]>>,
}

/// A decoded sheet tile: a sheet, or none.
#[derive(Clone, Debug, PartialEq)]
pub enum Sheet {
    /// No sheet in this tile (section 13.5).
    Empty(SurfaceKey),
    /// A sheet, boxed: its fixed fields are far larger than a key.
    Tile(Box<SheetTile>),
}

impl SheetTile {
    /// The top at vertex `(i, j)`, `i, j` in `-1 ..= 65`.
    pub fn top(&self, i: i64, j: i64) -> f32 {
        self.top[(i + 1) as usize + TOP_SIDE * (j + 1) as usize]
    }

    /// The parent's top at even vertex `(2k, 2m)`, `k, m` in `-1 ..= 33`.
    pub fn parent_top(&self, k: i64, m: i64) -> f32 {
        self.parent_top[(k + 1) as usize + PARENT_TOP_SIDE * (m + 1) as usize]
    }

    /// The terms `(c, s)` of rhythm `r` at vertex `(i, j)`, `i, j` in
    /// `0 ..= 64`.
    pub fn rhythm_term(&self, r: usize, i: usize, j: usize) -> [f32; 2] {
        self.rhythm_terms[r][i + TILE_VERTICES * j]
    }
}

/// True when `bytes` start with the sheet magic `3GSH`: the dispatch
/// between the kinds of tile under a surface key.
pub fn is_sheet(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[0..4] == MAGIC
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
fn le_f64(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

struct Header {
    flags: u16,
    state: u8,
    rhythms: u8,
    density: f64,
    refractive_index: f64,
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
    out.push(h.state);
    out.push(h.rhythms);
    out.extend_from_slice(&key.x.to_le_bytes());
    out.extend_from_slice(&key.y.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&h.density.to_le_bytes());
    out.extend_from_slice(&h.refractive_index.to_le_bytes());
    out.extend_from_slice(&h.block_len.to_le_bytes());
    debug_assert_eq!(out.len(), HEADER_LEN);
    out
}

/// The bytes of an empty sheet tile (section 13.5).
pub fn encode_empty(key: &SurfaceKey) -> Vec<u8> {
    header(
        key,
        &Header {
            flags: FLAG_EMPTY,
            state: 0,
            rhythms: 0,
            density: 0.0,
            refractive_index: 0.0,
            block_len: 0,
        },
    )
}

/// The bytes of `tile` (sections 13.2 to 13.4), the block compressed at
/// [`ZSTD_LEVEL`] or not. The header and the rhythm rates are never
/// compressed.
///
/// # Panics
///
/// Panics if a channel has the wrong length or there are more than
/// [`MAX_RHYTHMS`] rhythms.
pub fn encode(tile: &SheetTile, compression: Compression) -> Vec<u8> {
    let n = tile.rhythm_rates.len();
    assert!(n <= MAX_RHYTHMS);
    assert_eq!(tile.top.len(), TOP_COUNT);
    assert_eq!(tile.parent_top.len(), PARENT_TOP_COUNT);
    assert_eq!(tile.presence.len(), VERTEX_COUNT);
    assert_eq!(tile.parent_presence.len(), PARENT_COUNT);
    assert_eq!(tile.albedo.len(), VERTEX_COUNT);
    assert_eq!(tile.clarity.len(), VERTEX_COUNT);
    assert_eq!(tile.roughness.len(), VERTEX_COUNT);
    assert_eq!(tile.temperature.len(), VERTEX_COUNT);
    assert_eq!(tile.rhythm_terms.len(), n);
    assert_eq!(tile.parent_rhythm_terms.len(), n);
    assert!(tile.rhythm_terms.iter().all(|t| t.len() == VERTEX_COUNT));
    assert!(tile
        .parent_rhythm_terms
        .iter()
        .all(|t| t.len() == PARENT_COUNT));
    let len = block_len(n);
    let mut block = Vec::with_capacity(len);
    let f32s = |block: &mut Vec<u8>, v: &[f32]| {
        for x in v {
            block.extend_from_slice(&x.to_le_bytes());
        }
    };
    f32s(&mut block, &tile.top);
    f32s(&mut block, &tile.parent_top);
    block.extend_from_slice(&tile.presence);
    block.extend_from_slice(&tile.parent_presence);
    block.extend(tile.albedo.iter().flatten());
    block.extend_from_slice(&tile.clarity);
    block.extend_from_slice(&tile.roughness);
    f32s(&mut block, &tile.temperature);
    for terms in tile.rhythm_terms.iter().chain(&tile.parent_rhythm_terms) {
        for t in terms {
            f32s(&mut block, t);
        }
    }
    debug_assert_eq!(block.len(), len);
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
            state: tile.state.byte(),
            rhythms: n as u8,
            density: tile.density,
            refractive_index: tile.refractive_index,
            block_len: len as u64,
        },
    );
    for r in &tile.rhythm_rates {
        out.extend_from_slice(&r.to_le_bytes());
    }
    out.extend_from_slice(&payload);
    out
}

/// Checks `bytes` against `key` (section 13.6); the first failing rule.
pub fn validate(key: &SurfaceKey, bytes: &[u8]) -> Result<(), ValidationError> {
    decode(key, bytes).map(|_| ())
}

/// Decodes and validates `bytes` submitted under `key` (section 13.6):
/// length, magic, version, reserved fields and flag bits, key fields, then
/// the EMPTY rules, or the state, the rhythm count, the length of the
/// rhythm rates, the density, the refractive index, the rates, the block
/// length and the zstd frame, and the values (codes 1061 to 1075).
pub fn decode(key: &SurfaceKey, bytes: &[u8]) -> Result<Sheet, ValidationError> {
    let err = |code, reason: String| Err(ValidationError::new(code, reason));
    if bytes.len() < HEADER_LEN {
        return err(
            codes::SHEET_TOO_SHORT,
            format!("{} bytes, the header alone is {HEADER_LEN}", bytes.len()),
        );
    }
    if bytes[0..4] != MAGIC {
        return err(codes::SHEET_BAD_MAGIC, "magic is not 3GSH".into());
    }
    let version = le_u16(bytes, 4);
    if version != VERSION {
        return err(
            codes::SHEET_BAD_VERSION,
            format!("format_version: {version}, this library reads {VERSION}"),
        );
    }
    let flags = le_u16(bytes, 6);
    if flags & !(FLAG_EMPTY | FLAG_ZSTD) != 0 || le_u32(bytes, 28) != 0 {
        return err(
            codes::SHEET_RESERVED_NONZERO,
            "reserved field or flag bit set".into(),
        );
    }
    let found = (
        le_u64(bytes, 8),
        bytes[16],
        bytes[17],
        le_u32(bytes, 20),
        le_u32(bytes, 24),
    );
    if found != (key.frame_id, key.face, key.level, key.x, key.y) {
        return err(
            codes::SHEET_KEY_MISMATCH,
            format!("header names {found:?}, the key is {key}"),
        );
    }
    let (state, rhythms) = (bytes[18], usize::from(bytes[19]));
    let (density, refractive_index) = (le_f64(bytes, 32), le_f64(bytes, 40));
    let declared = le_u64(bytes, 48);
    if flags & FLAG_EMPTY != 0 {
        if flags & FLAG_ZSTD != 0
            || state != 0
            || rhythms != 0
            || density.to_bits() != 0
            || refractive_index.to_bits() != 0
            || declared != 0
            || bytes.len() != HEADER_LEN
        {
            return err(
                codes::SHEET_EMPTY_INVALID,
                "an empty sheet tile has state 0, no rhythms, zero density and refractive \
                 index, no ZSTD flag, block_len 0, and nothing after the header"
                    .into(),
            );
        }
        return Ok(Sheet::Empty(*key));
    }
    let Some(state) = State::from_byte(state) else {
        return err(
            codes::SHEET_STATE,
            format!("state {state}, 0 (solid) or 1 (fluid)"),
        );
    };
    if rhythms > MAX_RHYTHMS {
        return err(
            codes::SHEET_RHYTHM_COUNT,
            format!("{rhythms} rhythms, at most {MAX_RHYTHMS}"),
        );
    }
    let rates_end = HEADER_LEN + RATE_LEN * rhythms;
    if bytes.len() < rates_end {
        return err(
            codes::SHEET_TOO_SHORT,
            format!(
                "{} bytes, the header and {rhythms} rhythm rates are {rates_end}",
                bytes.len()
            ),
        );
    }
    if !(density.is_finite() && density > 0.0) {
        return err(codes::SHEET_DENSITY, format!("density {density} kg/m^3"));
    }
    if !(refractive_index.is_finite() && refractive_index >= 1.0) {
        return err(
            codes::SHEET_REFRACTIVE_INDEX,
            format!("refractive index {refractive_index}"),
        );
    }
    let rhythm_rates: Vec<f64> = (0..rhythms)
        .map(|k| le_f64(bytes, HEADER_LEN + RATE_LEN * k))
        .collect();
    if let Some(k) = rhythm_rates
        .iter()
        .position(|&w| !(w.is_finite() && w > 0.0))
    {
        return err(
            codes::SHEET_RHYTHM_RATE,
            format!("rhythm rate {k} is {} rad/s", rhythm_rates[k]),
        );
    }
    let len = block_len(rhythms);
    if declared != len as u64 {
        return err(
            codes::SHEET_BLOCK_LENGTH,
            format!("block_len {declared}, the block with {rhythms} rhythms is {len}"),
        );
    }
    let payload = &bytes[rates_end..];
    let block = if flags & FLAG_ZSTD != 0 {
        decompress(payload, len)
            .map_err(|e| ValidationError::new(codes::SHEET_BLOCK_LENGTH, e.reason))?
    } else {
        if payload.len() != len {
            return err(
                codes::SHEET_BLOCK_LENGTH,
                format!(
                    "{} bytes after the rhythm rates, the block is {len}",
                    payload.len()
                ),
            );
        }
        payload.to_vec()
    };
    let mut o = 0usize;
    let mut take = |n: usize| -> &[u8] {
        let s = &block[o..o + n];
        o += n;
        s
    };
    let f32s = |b: &[u8]| -> Vec<f32> {
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|x| f32::from_le_bytes(*x))
            .collect()
    };
    let pairs = |b: &[u8]| -> Vec<[f32; 2]> {
        b.as_chunks::<8>()
            .0
            .iter()
            .map(|x| {
                [
                    f32::from_le_bytes([x[0], x[1], x[2], x[3]]),
                    f32::from_le_bytes([x[4], x[5], x[6], x[7]]),
                ]
            })
            .collect()
    };
    let top = f32s(take(4 * TOP_COUNT));
    let parent_top = f32s(take(4 * PARENT_TOP_COUNT));
    let presence = take(VERTEX_COUNT).to_vec();
    let parent_presence = take(PARENT_COUNT).to_vec();
    let albedo = take(3 * VERTEX_COUNT).as_chunks::<3>().0.to_vec();
    let clarity = take(VERTEX_COUNT).to_vec();
    let roughness = take(VERTEX_COUNT).to_vec();
    let temperature = f32s(take(4 * VERTEX_COUNT));
    let rhythm_terms: Vec<Vec<[f32; 2]>> = (0..rhythms)
        .map(|_| pairs(take(8 * VERTEX_COUNT)))
        .collect();
    let parent_rhythm_terms: Vec<Vec<[f32; 2]>> = (0..rhythms)
        .map(|_| pairs(take(8 * PARENT_COUNT)))
        .collect();
    for (name, list) in [("top", &top), ("parent top", &parent_top)] {
        if let Some(i) = list.iter().position(|h| !h.is_finite()) {
            return err(codes::SHEET_TOP, format!("{name} {i} is {}", list[i]));
        }
    }
    if let Some(i) = temperature
        .iter()
        .position(|&t| !(t.is_finite() && t >= 0.0))
    {
        return err(
            codes::SHEET_TEMPERATURE,
            format!("temperature {i} is {} K", temperature[i]),
        );
    }
    for (name, all) in [
        ("rhythm", &rhythm_terms),
        ("parent rhythm", &parent_rhythm_terms),
    ] {
        for (k, terms) in all.iter().enumerate() {
            if let Some(i) = terms.iter().position(|t| !t.iter().all(|x| x.is_finite())) {
                return err(
                    codes::SHEET_RHYTHM_TERM,
                    format!("{name} {k} term {i} is {:?}", terms[i]),
                );
            }
        }
    }
    Ok(Sheet::Tile(Box::new(SheetTile {
        key: *key,
        state,
        density,
        refractive_index,
        rhythm_rates,
        top,
        parent_top,
        presence,
        parent_presence,
        albedo,
        clarity,
        roughness,
        temperature,
        rhythm_terms,
        parent_rhythm_terms,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SurfaceKey {
        SurfaceKey::new(7, 2, 3, 5, 6).unwrap()
    }

    fn tile(rhythms: usize) -> SheetTile {
        SheetTile {
            key: key(),
            state: State::Fluid,
            density: 1234.5,
            refractive_index: 1.25,
            rhythm_rates: (0..rhythms).map(|k| 0.001 * (k + 1) as f64).collect(),
            top: (0..TOP_COUNT).map(|i| (i % 83) as f32 - 3.0).collect(),
            parent_top: (0..PARENT_TOP_COUNT).map(|i| (i % 29) as f32).collect(),
            presence: (0..VERTEX_COUNT).map(|i| (i % 256) as u8).collect(),
            parent_presence: vec![255; PARENT_COUNT],
            albedo: vec![[40, 50, 60]; VERTEX_COUNT],
            clarity: (0..VERTEX_COUNT).map(|i| (i % 7) as u8).collect(),
            roughness: vec![20; VERTEX_COUNT],
            temperature: vec![211.5; VERTEX_COUNT],
            rhythm_terms: (0..rhythms)
                .map(|k| vec![[k as f32, -0.5]; VERTEX_COUNT])
                .collect(),
            parent_rhythm_terms: (0..rhythms)
                .map(|k| vec![[0.25, k as f32]; PARENT_COUNT])
                .collect(),
        }
    }

    #[test]
    fn round_trips() {
        for n in [0, 2, MAX_RHYTHMS] {
            let t = tile(n);
            for c in [Compression::None, Compression::Zstd] {
                let b = encode(&t, c);
                assert_eq!(
                    decode(&key(), &b),
                    Ok(Sheet::Tile(Box::new(t.clone()))),
                    "{n}"
                );
                assert!(is_sheet(&b));
            }
            assert_eq!(
                encode(&t, Compression::None).len(),
                HEADER_LEN + RATE_LEN * n + block_len(n)
            );
        }
        let e = encode_empty(&key());
        assert_eq!(e.len(), HEADER_LEN);
        assert_eq!(decode(&key(), &e), Ok(Sheet::Empty(key())));
        assert!(is_sheet(&e) && !is_sheet(&e[..3]));
    }

    #[test]
    fn rates_stay_uncompressed() {
        let t = tile(2);
        let b = encode(&t, Compression::Zstd);
        assert_eq!(le_f64(&b, HEADER_LEN), 0.001);
        assert_eq!(le_f64(&b, HEADER_LEN + RATE_LEN), 0.002);
    }

    #[test]
    fn accessors() {
        let t = tile(1);
        assert_eq!(t.top(-1, -1), t.top[0]);
        assert_eq!(t.top(65, 65), t.top[TOP_COUNT - 1]);
        assert_eq!(t.top(0, 1), t.top[1 + 2 * TOP_SIDE]);
        assert_eq!(t.parent_top(33, 33), t.parent_top[PARENT_TOP_COUNT - 1]);
        assert_eq!(t.rhythm_term(0, 3, 0), [0.0, -0.5]);
    }

    #[test]
    fn rules() {
        let b = encode(&tile(2), Compression::None);
        let code = |b: &[u8]| decode(&key(), b).unwrap_err().code;
        assert_eq!(code(&b[..HEADER_LEN - 1]), codes::SHEET_TOO_SHORT);
        assert_eq!(code(&b[..HEADER_LEN + 8]), codes::SHEET_TOO_SHORT);
        let set = |o: usize, v: &[u8]| {
            let mut m = b.clone();
            m[o..o + v.len()].copy_from_slice(v);
            code(&m)
        };
        assert_eq!(set(3, b"F"), codes::SHEET_BAD_MAGIC);
        assert_eq!(set(4, &[2]), codes::SHEET_BAD_VERSION);
        assert_eq!(set(6, &[4]), codes::SHEET_RESERVED_NONZERO);
        assert_eq!(set(29, &[1]), codes::SHEET_RESERVED_NONZERO);
        assert_eq!(set(20, &[9]), codes::SHEET_KEY_MISMATCH);
        assert_eq!(set(18, &[2]), codes::SHEET_STATE);
        assert_eq!(set(19, &[17]), codes::SHEET_RHYTHM_COUNT);
        assert_eq!(set(32, &0.0f64.to_le_bytes()), codes::SHEET_DENSITY);
        assert_eq!(
            set(40, &0.5f64.to_le_bytes()),
            codes::SHEET_REFRACTIVE_INDEX
        );
        assert_eq!(
            set(HEADER_LEN + 8, &f64::NAN.to_le_bytes()),
            codes::SHEET_RHYTHM_RATE
        );
        assert_eq!(set(48, &[0]), codes::SHEET_BLOCK_LENGTH);
        assert_eq!(code(&b[..b.len() - 1]), codes::SHEET_BLOCK_LENGTH);
        let block = HEADER_LEN + 16;
        assert_eq!(set(block, &f32::NAN.to_le_bytes()), codes::SHEET_TOP);
        let temp = block + BLOCK_FIXED_LEN - 4 * VERTEX_COUNT;
        assert_eq!(
            set(temp, &(-1.0f32).to_le_bytes()),
            codes::SHEET_TEMPERATURE
        );
        assert_eq!(
            set(b.len() - 4, &f32::INFINITY.to_le_bytes()),
            codes::SHEET_RHYTHM_TERM
        );
        let mut m = encode_empty(&key());
        m[18] = 1;
        assert_eq!(code(&m), codes::SHEET_EMPTY_INVALID);
    }
}
