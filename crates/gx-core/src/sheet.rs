//! Sheet tiles: matter lying over a frame's base surface.
//!
//! Implements `matter-format.md` section 13 (sheet tiles). A sheet tile
//! gives, on the keys and vertex grid of surface tiles (section 10.1,
//! [`crate::surface`]), the top of a layer of matter that lies over the
//! frame's base surface, where the sheet is present, how it looks, and the
//! rhythms that move its top. A frame's sheets are stacked in layer order:
//! at a vertex, what is below a sheet is the highest of the base surface's
//! height and the tops of the earlier sheets present there, and the
//! sheet's thickness is its top minus what is below it (section 13.1).
//! Where it is not present, or its top is not above what is below it, it
//! has no matter. Sheet layers (`client-compute.md` section 2.2) emit them
//! under surface keys. Nothing here knows what the matter is.
//!
//! # Layout (sections 13.2 to 13.5)
//!
//! A 48-byte header, then the rhythm rates (`f64` each, strictly
//! ascending, never compressed), then the block, compressed as one zstd
//! frame or not:
//!
//! | Offset | Type | Field |
//! |---|---|---|
//! | 0 | `[u8; 4]` | magic `3GSH` |
//! | 4 | `u16` | format version, 1, 2, or 3 |
//! | 6 | `u16` | flags: bit 0 EMPTY, bit 1 ZSTD, bit 2 ENDS (versions 2 and 3, only with EMPTY) |
//! | 8 | `u64` | frame id |
//! | 16 | `u8` | face |
//! | 17 | `u8` | level |
//! | 18 | `u8` | state: 1 solid, 2 fluid (section 3.3) |
//! | 19 | `u8` | rhythm count, 0 to [`MAX_RHYTHMS`] |
//! | 20 | `u32` | x |
//! | 24 | `u32` | y |
//! | 28 | `u32` | reserved, 0 |
//! | 32 | `f32` | density, kg/m^3 |
//! | 36 | `f32` | refractive index |
//! | 40 | `u64` | `block_len` |
//!
//! The block:
//!
//! | Channel | Type | Count |
//! |---|---|---|
//! | top | `f32` | [`TOP_SIDE`] squared, with the border ring |
//! | parent top | `f32` | [`PARENT_TOP_SIDE`] squared, with the border ring |
//! | presence | `u8` | [`VERTEX_COUNT`] |
//! | parent presence | `u8` | [`PARENT_COUNT`] |
//! | albedo | `u8 x 3` (versions 1 and 2) or `u16 x 3` (version 3) | [`VERTEX_COUNT`], long to short wavelength |
//! | clarity | `u8 x 3` | [`VERTEX_COUNT`], long to short wavelength |
//! | roughness | `u8` | [`VERTEX_COUNT`] |
//! | radiating temperature | `f32` | [`VERTEX_COUNT`] |
//! | rhythm terms | `f32` | per rhythm, [`RHYTHM_COUNT`] cosine coefficients then [`RHYTHM_COUNT`] sine coefficients |
//! | parent rhythm terms | `f32` | per rhythm, [`PARENT_RHYTHM_COUNT`] cosine coefficients then [`PARENT_RHYTHM_COUNT`] sine coefficients |
//!
//! Tops are meters above the frame's reference ellipsoid along its normal,
//! as surface heights are (section 10.1). Presence and roughness are read
//! as `value / 255`, albedo as `value / 255` in versions 1 and 2 and
//! `value / 65535` in version 3; the sheet is present where the interpolated
//! presence is at least one half. Clarity is a code `v` per band: the
//! extinction inside the matter is 0 per meter for `v = 0` and
//! `10^((v - 160) / 32)` per meter otherwise.
//! Rhythm terms are stored at the vertices `(8p, 8q)`, `p, q` in 0 to 8,
//! and parent rhythm terms at `(16p, 16q)`, `p, q` in 0 to 4. A rhythm
//! `k` with rate `w_k` (radians per second) and coefficients `a_k`, `b_k`
//! (bilinear between the stored vertices) moves the top by
//! `a_k cos(w_k t) + b_k sin(w_k t)` meters, where `t` is the layer's span
//! time in seconds (section 13.4). The parent values are the parent tile's,
//! at level 0 the tile's own. An empty tile is the 48-byte header alone
//! with EMPTY set and every other field 0 (section 13.5).
//!
//! # Versions (sections 13.2, 13.3, 13.5, and 13.6)
//!
//! Version 2 adds the ENDS flag and changes nothing else: an empty tile of
//! version 2 or 3 may set ENDS ([`encode_empty_ends`], [`ends`]), the
//! layer's statement that every tile below it is empty too, so a client
//! never asks for them (`client-compute.md` section 2.4). ENDS is valid
//! only in versions 2 and 3 and only with EMPTY (1079 otherwise). Version 3
//! stores the albedo in 16 bits and changes nothing else. A decoded tile
//! holds its albedo as 16 bit values ([`SheetTile::albedo`]): a version 1
//! or 2 value `v` is held as `257 v`, so `value / 65535` is exactly
//! `v / 255` and both widths are carried without loss. [`encode`] writes
//! version 1 and [`encode_v3`] version 3.
//!
//! # Evaluation (shared by every renderer build)
//!
//! `rendering.md` section 7 items 9 to 12 and section 6 rule 5: the
//! renderer builds call these, and none of the per-vertex ones allocates.
//!
//! - Rhythms (section 13.4): [`rhythm_phases`] once per tile and moment,
//!   [`rhythm_grid`] and [`parent_rhythm_grid`] for the offsets at the
//!   stored vertices, [`rhythm_at`] and [`parent_rhythm_at`] for the
//!   bilinear offset at any vertex.
//! - The stack (section 13.1): [`below`], [`thickness`], [`present`].
//! - Clarity (section 13.3, `rendering.md` items 10 and 11):
//!   [`extinction`], [`transmittance`], [`hides`], [`mirror_reflectance`].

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

/// Vertex spacing of the stored rhythm terms: they lie at `(8p, 8q)`.
pub const RHYTHM_STEP: usize = 8;

/// Stored rhythm terms per side: `p` in 0 to 8.
pub const RHYTHM_SIDE: usize = 9;

/// Cosine (or sine) coefficients per rhythm per tile.
pub const RHYTHM_COUNT: usize = RHYTHM_SIDE * RHYTHM_SIDE;

/// Vertex spacing of the stored parent rhythm terms: they lie at
/// `(16p, 16q)`.
pub const PARENT_RHYTHM_STEP: usize = 16;

/// Stored parent rhythm terms per side: `p` in 0 to 4.
pub const PARENT_RHYTHM_SIDE: usize = 5;

/// Parent cosine (or sine) coefficients per rhythm per tile.
pub const PARENT_RHYTHM_COUNT: usize = PARENT_RHYTHM_SIDE * PARENT_RHYTHM_SIDE;

/// The most rhythms a tile carries.
pub const MAX_RHYTHMS: usize = 16;

/// Sheet tile format version written by [`encode`] and [`encode_empty`]:
/// albedo in 8 bits.
pub const VERSION: u16 = 1;

/// Sheet tile format version that adds the ENDS flag (sections 13.2 and
/// 13.5), written by [`encode_empty_ends`].
pub const VERSION_ENDS: u16 = 2;

/// Sheet tile format version with the albedo in 16 bits (section 13.3),
/// written by [`encode_v3`].
pub const VERSION_ALBEDO_16: u16 = 3;

/// Magic bytes `3GSH`.
pub const MAGIC: [u8; 4] = *b"3GSH";

/// Header length, bytes. The rhythm rates follow it.
pub const HEADER_LEN: usize = 48;

/// Bytes per rhythm rate.
pub const RATE_LEN: usize = 8;

/// Flag: no sheet in this tile.
pub const FLAG_EMPTY: u16 = 1;

/// Flag: the block is one zstd frame.
pub const FLAG_ZSTD: u16 = 2;

/// Flag (versions 2 and 3, only with EMPTY): every tile of the layer below
/// this one is empty too (section 13.5).
pub const FLAG_ENDS: u16 = 4;

/// Bytes of one albedo value in a tile of format `version` (section 13.3):
/// 1 in versions 1 and 2, 2 in version 3.
pub const fn albedo_bytes(version: u16) -> usize {
    if version >= VERSION_ALBEDO_16 {
        2
    } else {
        1
    }
}

/// The 16 bit albedo value that holds the 8 bit value `v` without loss:
/// `257 v`, so `257 v / 65535` is exactly `v / 255`.
pub const fn albedo_from_u8(v: u8) -> u16 {
    v as u16 * 257
}

/// The 8 bit albedo value nearest the 16 bit value `v`: `v / 257`, rounded
/// to nearest. Exact for every value of [`albedo_from_u8`].
pub const fn albedo_to_u8(v: u16) -> u8 {
    ((v as u32 + 128) / 257) as u8
}

/// A stored 16 bit albedo value as a ratio, `value / 65535`.
pub fn albedo_ratio(v: u16) -> f32 {
    f32::from(v) / 65535.0
}

/// Block length without rhythms, bytes, of a tile of version 1 or 2
/// (section 13.3): tops, parent tops, presence, parent presence, albedo,
/// clarity, roughness, and radiating temperature. Version 3 adds
/// `3 * VERTEX_COUNT` for the wider albedo ([`block_len_v`]).
pub const BLOCK_FIXED_LEN: usize = 4 * TOP_COUNT
    + 4 * PARENT_TOP_COUNT
    + VERTEX_COUNT
    + PARENT_COUNT
    + 3 * VERTEX_COUNT
    + 3 * VERTEX_COUNT
    + VERTEX_COUNT
    + 4 * VERTEX_COUNT;

/// Block bytes each rhythm adds: its cosine and sine coefficients and its
/// parent's, `8 * (9^2 + 5^2)`.
pub const RHYTHM_BLOCK_LEN: usize = 8 * (RHYTHM_COUNT + PARENT_RHYTHM_COUNT);

/// Block length, bytes, of a tile of version 1 or 2 with `rhythms` rhythms
/// (section 13.3).
pub const fn block_len(rhythms: usize) -> usize {
    BLOCK_FIXED_LEN + rhythms * RHYTHM_BLOCK_LEN
}

/// Block length, bytes, of a tile of format `version` with `rhythms`
/// rhythms (section 13.3): [`block_len`] plus `(A - 1) * 3 * 65^2`, `A`
/// the bytes of one albedo value ([`albedo_bytes`]).
pub const fn block_len_v(version: u16, rhythms: usize) -> usize {
    block_len(rhythms) + (albedo_bytes(version) - 1) * 3 * VERTEX_COUNT
}

/// The state of a sheet's matter: the state enum of section 3.3, solid or
/// fluid (section 13.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Holds its shape: byte 1.
    Solid,
    /// Flows: byte 2.
    Fluid,
}

impl State {
    /// The stored byte.
    pub fn byte(self) -> u8 {
        match self {
            State::Solid => 1,
            State::Fluid => 2,
        }
    }

    /// The state of a stored byte, `None` for any other value.
    pub fn from_byte(b: u8) -> Option<State> {
        match b {
            1 => Some(State::Solid),
            2 => Some(State::Fluid),
            _ => None,
        }
    }
}

/// The coefficients of one rhythm on one grid, meters, row major with `q`
/// outer: [`RHYTHM_COUNT`] each for a tile's own terms,
/// [`PARENT_RHYTHM_COUNT`] each for the parent's.
#[derive(Clone, Debug, PartialEq)]
pub struct RhythmTerms {
    /// The cosine coefficients `a`.
    pub cos: Vec<f32>,
    /// The sine coefficients `b`.
    pub sin: Vec<f32>,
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
    pub density: f32,
    /// Refractive index of the sheet's matter, at least 1.
    pub refractive_index: f32,
    /// Angular rate of each rhythm, radians per second, strictly
    /// ascending, at most [`MAX_RHYTHMS`].
    pub rhythm_rates: Vec<f64>,
    /// The top, meters above the reference ellipsoid, at vertices `(i, j)`
    /// for `i, j` in `-1 ..= 65`: [`TOP_COUNT`] values.
    pub top: Vec<f32>,
    /// The parent's top at this tile's even vertices `(2k, 2m)`, `k, m` in
    /// `-1 ..= 33` (at level 0 the tile's own): [`PARENT_TOP_COUNT`] values.
    pub parent_top: Vec<f32>,
    /// Presence per vertex, `value / 255`; interpolated between vertices,
    /// the sheet is present where it is at least one half.
    pub presence: Vec<u8>,
    /// The parent's presence at this tile's even vertices `(2k, 2m)`,
    /// `k, m` in 0 to 32: [`PARENT_COUNT`] values.
    pub parent_presence: Vec<u8>,
    /// Albedo per vertex in three bands, long to short wavelength, as 16
    /// bit values read as `value / 65535` ([`albedo_ratio`]): the
    /// reflectance of the matter where it is thick enough to hide what is
    /// below it. A tile of version 1 or 2 stores `v` in 8 bits and is held
    /// here as `257 v` ([`albedo_from_u8`]), exactly `v / 255`.
    pub albedo: Vec<[u16; 3]>,
    /// Clarity per vertex in three bands, long to short wavelength: code
    /// `v` gives an extinction inside the matter of 0 per meter for `v = 0`
    /// and `10^((v - 160) / 32)` per meter otherwise.
    pub clarity: Vec<[u8; 3]>,
    /// Roughness of the top per vertex, `value / 255`.
    pub roughness: Vec<u8>,
    /// Radiating temperature of the top per vertex, kelvin.
    pub temperature: Vec<f32>,
    /// Per rhythm, in the order of `rhythm_rates`, its coefficients at the
    /// vertices `(8p, 8q)`, `p, q` in 0 to 8.
    pub rhythm_terms: Vec<RhythmTerms>,
    /// Per rhythm, the parent's coefficients at this tile's vertices
    /// `(16p, 16q)`, `p, q` in 0 to 4 (at level 0 the tile's own).
    pub parent_rhythm_terms: Vec<RhythmTerms>,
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

    /// The coefficients `[a, b]` of rhythm `r` at the stored vertex
    /// `(8p, 8q)`, `p, q` in `0 ..= 8`.
    pub fn rhythm_term(&self, r: usize, p: usize, q: usize) -> [f32; 2] {
        let t = &self.rhythm_terms[r];
        let n = p + RHYTHM_SIDE * q;
        [t.cos[n], t.sin[n]]
    }

    /// The albedo at vertex `n` (row major, `j` outer) in three bands, as
    /// ratios in 0 to 1.
    pub fn albedo_at(&self, n: usize) -> [f32; 3] {
        self.albedo[n].map(albedo_ratio)
    }

    /// The parent's coefficients `[a, b]` of rhythm `r` at the stored
    /// vertex `(16p, 16q)`, `p, q` in `0 ..= 4`.
    pub fn parent_rhythm_term(&self, r: usize, p: usize, q: usize) -> [f32; 2] {
        let t = &self.parent_rhythm_terms[r];
        let n = p + PARENT_RHYTHM_SIDE * q;
        [t.cos[n], t.sin[n]]
    }
}

/// True when `bytes` start with the sheet magic `3GSH`: the dispatch
/// between the kinds of tile under a surface key.
pub fn is_sheet(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[0..4] == MAGIC
}

/// True when `bytes` carry the ENDS flag (section 13.5). Reads the header
/// alone (the length, the magic, and the flag bit) and is meant for bytes
/// that have been validated: then it is true exactly for a valid empty
/// tile of version 2 or 3 flagged ENDS.
pub fn ends(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_LEN && is_sheet(bytes) && le_u16(bytes, 6) & FLAG_ENDS != 0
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
fn le_f64(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

struct Header {
    version: u16,
    flags: u16,
    state: u8,
    rhythms: u8,
    density: f32,
    refractive_index: f32,
    block_len: u64,
}

fn header(key: &SurfaceKey, h: &Header) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&h.version.to_le_bytes());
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

/// The bytes of an empty sheet tile (section 13.5), version 1.
pub fn encode_empty(key: &SurfaceKey) -> Vec<u8> {
    empty(key, VERSION, FLAG_EMPTY)
}

/// The bytes of an empty sheet tile of version 2 flagged ENDS (section
/// 13.5): the header alone with EMPTY and ENDS set. The layer says every
/// tile below `key` is empty too.
pub fn encode_empty_ends(key: &SurfaceKey) -> Vec<u8> {
    empty(key, VERSION_ENDS, FLAG_EMPTY | FLAG_ENDS)
}

fn empty(key: &SurfaceKey, version: u16, flags: u16) -> Vec<u8> {
    header(
        key,
        &Header {
            version,
            flags,
            state: 0,
            rhythms: 0,
            density: 0.0,
            refractive_index: 0.0,
            block_len: 0,
        },
    )
}

/// The bytes of `tile` as version 1 (sections 13.2 to 13.4), the block
/// compressed at [`ZSTD_LEVEL`] or not. The header and the rhythm rates are
/// never compressed. The albedo is written in 8 bits, each value the
/// nearest of [`albedo_to_u8`]: exact for a tile decoded from version 1 or
/// 2. [`encode_v3`] keeps all 16 bits.
///
/// # Panics
///
/// Panics if a channel has the wrong length or there are more than
/// [`MAX_RHYTHMS`] rhythms. The value rules of section 13.6 are not
/// checked here: [`decode`] checks them.
pub fn encode(tile: &SheetTile, compression: Compression) -> Vec<u8> {
    encode_version(tile, compression, VERSION)
}

/// The bytes of `tile` as version 3 (sections 13.2 to 13.4): as [`encode`]
/// with the albedo written in 16 bits, every value kept.
///
/// # Panics
///
/// As [`encode`].
pub fn encode_v3(tile: &SheetTile, compression: Compression) -> Vec<u8> {
    encode_version(tile, compression, VERSION_ALBEDO_16)
}

fn encode_version(tile: &SheetTile, compression: Compression, version: u16) -> Vec<u8> {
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
    assert!(tile
        .rhythm_terms
        .iter()
        .all(|t| t.cos.len() == RHYTHM_COUNT && t.sin.len() == RHYTHM_COUNT));
    assert!(tile
        .parent_rhythm_terms
        .iter()
        .all(|t| t.cos.len() == PARENT_RHYTHM_COUNT && t.sin.len() == PARENT_RHYTHM_COUNT));
    let len = block_len_v(version, n);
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
    if albedo_bytes(version) == 2 {
        for v in tile.albedo.iter().flatten() {
            block.extend_from_slice(&v.to_le_bytes());
        }
    } else {
        block.extend(tile.albedo.iter().flatten().map(|&v| albedo_to_u8(v)));
    }
    block.extend(tile.clarity.iter().flatten());
    block.extend_from_slice(&tile.roughness);
    f32s(&mut block, &tile.temperature);
    for terms in tile.rhythm_terms.iter().chain(&tile.parent_rhythm_terms) {
        f32s(&mut block, &terms.cos);
        f32s(&mut block, &terms.sin);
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
            version,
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
/// length, magic, version (1, 2, or 3), reserved fields and flag bits, ENDS
/// (only in versions 2 and 3 and only with EMPTY, 1079), key fields, then
/// the EMPTY rules, or the state, the rhythm count, the density, the
/// refractive index, the length of the rhythm rates and the rates (finite,
/// positive, strictly ascending), the block length and the zstd frame, and
/// the values (codes 1061 to 1075). The block length follows the version
/// ([`block_len_v`]). A tile flagged ENDS decodes as [`Sheet::Empty`], as a
/// plain empty tile does.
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
    if !(VERSION..=VERSION_ALBEDO_16).contains(&version) {
        return err(
            codes::SHEET_BAD_VERSION,
            format!("format_version: {version}, this library reads 1, 2, and 3"),
        );
    }
    let flags = le_u16(bytes, 6);
    if flags & !(FLAG_EMPTY | FLAG_ZSTD | FLAG_ENDS) != 0 || le_u32(bytes, 28) != 0 {
        return err(
            codes::SHEET_RESERVED_NONZERO,
            "reserved field or flag bit set".into(),
        );
    }
    if flags & FLAG_ENDS != 0 && (version < VERSION_ENDS || flags & FLAG_EMPTY == 0) {
        return err(
            codes::SHEET_ENDS,
            format!("ENDS is set on a tile of version {version} or without EMPTY"),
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
    let (density, refractive_index) = (le_f32(bytes, 32), le_f32(bytes, 36));
    let declared = le_u64(bytes, 40);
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
            format!("state {state}, 1 (solid) or 2 (fluid)"),
        );
    };
    if rhythms > MAX_RHYTHMS {
        return err(
            codes::SHEET_RHYTHM_COUNT,
            format!("{rhythms} rhythms, at most {MAX_RHYTHMS}"),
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
    if let Some(k) = rhythm_rates.windows(2).position(|w| w[1] <= w[0]) {
        return err(
            codes::SHEET_RHYTHM_RATE,
            format!(
                "rhythm rate {} is {} rad/s, not above rate {k}, {} rad/s",
                k + 1,
                rhythm_rates[k + 1],
                rhythm_rates[k]
            ),
        );
    }
    let len = block_len_v(version, rhythms);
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
    let top = f32s(take(4 * TOP_COUNT));
    let parent_top = f32s(take(4 * PARENT_TOP_COUNT));
    let presence = take(VERTEX_COUNT).to_vec();
    let parent_presence = take(PARENT_COUNT).to_vec();
    let albedo = if albedo_bytes(version) == 2 {
        take(6 * VERTEX_COUNT)
            .as_chunks::<6>()
            .0
            .iter()
            .map(|a| {
                [
                    u16::from_le_bytes([a[0], a[1]]),
                    u16::from_le_bytes([a[2], a[3]]),
                    u16::from_le_bytes([a[4], a[5]]),
                ]
            })
            .collect()
    } else {
        take(3 * VERTEX_COUNT)
            .as_chunks::<3>()
            .0
            .iter()
            .map(|a| a.map(albedo_from_u8))
            .collect()
    };
    let clarity = take(3 * VERTEX_COUNT).as_chunks::<3>().0.to_vec();
    let roughness = take(VERTEX_COUNT).to_vec();
    let temperature = f32s(take(4 * VERTEX_COUNT));
    let mut terms = |n: usize| -> Vec<RhythmTerms> {
        (0..rhythms)
            .map(|_| RhythmTerms {
                cos: f32s(take(4 * n)),
                sin: f32s(take(4 * n)),
            })
            .collect()
    };
    let rhythm_terms = terms(RHYTHM_COUNT);
    let parent_rhythm_terms = terms(PARENT_RHYTHM_COUNT);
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
        for (k, t) in all.iter().enumerate() {
            for (part, list) in [("cosine", &t.cos), ("sine", &t.sin)] {
                if let Some(i) = list.iter().position(|x| !x.is_finite()) {
                    return err(
                        codes::SHEET_RHYTHM_TERM,
                        format!("{name} {k} {part} coefficient {i} is {}", list[i]),
                    );
                }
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

// Rhythms (section 13.4).

/// The `(cos, sin)` of each rhythm's phase at time `t_seconds` (section
/// 13.4): `(cos(w_k t), sin(w_k t))` for the rate `w_k` of rhythm `k`, the
/// product `w_k t` formed in `f64` and its cosine and sine taken with the
/// library's deterministic math ([`crate::detmath`]), so every build gets
/// the same bits. `t_seconds` is the layer's span time at the moment drawn.
/// Entries past `rates.len()` are `(0, 0)`. Called once per tile and
/// moment, not per vertex.
///
/// # Panics
///
/// Panics if there are more than [`MAX_RHYTHMS`] rates.
pub fn rhythm_phases(rates: &[f64], t_seconds: f64) -> [(f64, f64); MAX_RHYTHMS] {
    assert!(rates.len() <= MAX_RHYTHMS);
    let mut out = [(0.0, 0.0); MAX_RHYTHMS];
    for (o, &w) in out.iter_mut().zip(rates) {
        let x = w * t_seconds;
        *o = (crate::detmath::cos(x), crate::detmath::sin(x));
    }
    out
}

/// Sums `a_k c_k + b_k s_k` over the rhythms at each stored vertex, in
/// `f64`, rounded once to `f32`.
fn sum_rhythms<const N: usize>(terms: &[RhythmTerms], phases: &[(f64, f64)]) -> [f32; N] {
    assert!(phases.len() >= terms.len(), "a phase for every rhythm");
    let mut out = [0.0f32; N];
    for (n, o) in out.iter_mut().enumerate() {
        let mut sum = 0.0f64;
        for (t, &(c, s)) in terms.iter().zip(phases) {
            sum += f64::from(t.cos[n]) * c + f64::from(t.sin[n]) * s;
        }
        *o = sum as f32;
    }
    out
}

/// The offset of the top from its stored height, meters, at the tile's
/// stored rhythm vertices `(8p, 8q)`, `p, q` in 0 to 8, row major with `q`
/// outer, for the phases of [`rhythm_phases`] (section 13.4). 0 everywhere
/// for a tile without rhythms. [`rhythm_at`] interpolates it to any vertex.
///
/// # Panics
///
/// Panics if `phases` has fewer entries than the tile has rhythms.
pub fn rhythm_grid(tile: &SheetTile, phases: &[(f64, f64)]) -> [f32; RHYTHM_COUNT] {
    sum_rhythms(&tile.rhythm_terms, phases)
}

/// The parent top's offset, meters, at this tile's vertices `(16p, 16q)`,
/// `p, q` in 0 to 4, from the parent rhythm terms, for the morph (section
/// 13.4, `rendering.md` section 7 item 12). [`parent_rhythm_at`]
/// interpolates it to any vertex.
///
/// # Panics
///
/// Panics if `phases` has fewer entries than the tile has rhythms.
pub fn parent_rhythm_grid(tile: &SheetTile, phases: &[(f64, f64)]) -> [f32; PARENT_RHYTHM_COUNT] {
    sum_rhythms(&tile.parent_rhythm_terms, phases)
}

/// Bilinear interpolation on a grid of `SIDE` stored values per side, one
/// every `STEP` vertices. Exact at the stored vertices, and along a tile
/// edge it depends only on the two stored values of that edge.
fn bilinear<const SIDE: usize, const STEP: u32>(grid: &[f32], i: u32, j: u32) -> f32 {
    let last = (SIDE - 2) as u32;
    let p = (i / STEP).min(last);
    let q = (j / STEP).min(last);
    let step = STEP as f32;
    let fx = (i - p * STEP) as f32 / step;
    let fy = (j - q * STEP) as f32 / step;
    let n = p as usize + SIDE * q as usize;
    let (g00, g10, g01, g11) = (grid[n], grid[n + 1], grid[n + SIDE], grid[n + SIDE + 1]);
    let row0 = (1.0 - fx) * g00 + fx * g10;
    let row1 = (1.0 - fx) * g01 + fx * g11;
    (1.0 - fy) * row0 + fy * row1
}

/// The rhythm offset, meters, at vertex `(i, j)`, `i, j` in 0 to 64:
/// bilinear in `i` and `j` between the four stored vertices `(8p, 8q)`
/// around it (section 13.4), exact at the stored vertices. Two tiles built
/// from one function give equal offsets on their shared edge. No
/// allocation.
///
/// # Panics
///
/// Panics if `i` or `j` is above 64.
pub fn rhythm_at(grid: &[f32; RHYTHM_COUNT], i: u32, j: u32) -> f32 {
    assert!(i <= 64 && j <= 64);
    bilinear::<RHYTHM_SIDE, { RHYTHM_STEP as u32 }>(grid, i, j)
}

/// The parent's rhythm offset, meters, at this tile's vertex `(i, j)`, `i,
/// j` in 0 to 64: bilinear between the stored vertices `(16p, 16q)` around
/// it, as [`rhythm_at`] is between `(8p, 8q)` (section 13.4).
///
/// # Panics
///
/// Panics if `i` or `j` is above 64.
pub fn parent_rhythm_at(grid: &[f32; PARENT_RHYTHM_COUNT], i: u32, j: u32) -> f32 {
    assert!(i <= 64 && j <= 64);
    bilinear::<PARENT_RHYTHM_SIDE, { PARENT_RHYTHM_STEP as u32 }>(grid, i, j)
}

// The stack (section 13.1).

/// What is below a sheet at a vertex (section 13.1): the highest of the
/// base surface's height and the tops of the earlier sheets, in layer
/// order, that are present there. Each earlier sheet is `(present, top)`.
/// Heights are meters above the reference ellipsoid.
pub fn below(base_height: f32, earlier_tops: &[(bool, f32)]) -> f32 {
    earlier_tops
        .iter()
        .filter(|&&(present, _)| present)
        .fold(base_height, |h, &(_, top)| h.max(top))
}

/// A sheet's thickness at a vertex, meters (section 13.1): its top minus
/// what is below it ([`below`]), or 0 where it is not present or its top is
/// not above what is below it.
pub fn thickness(top: f32, below: f32, present: bool) -> f32 {
    if present && top > below {
        top - below
    } else {
        0.0
    }
}

/// True when a stored presence value means the sheet is present (section
/// 13.3): `presence / 255` is at least one half, that is a value of 128 or
/// more.
pub fn present(presence: u8) -> bool {
    u16::from(presence) * 2 >= 255
}

// Clarity (section 13.3, `rendering.md` section 7 items 10 and 11).

/// `ln 10`.
const LN_10: f64 = core::f64::consts::LN_10;

/// `10^x` with the library's deterministic math.
fn pow10(x: f64) -> f64 {
    crate::detmath::exp(x * LN_10)
}

/// The extinction of light inside a sheet's matter, per meter, for one
/// band's clarity code `v` (section 13.3): 0 for `v = 0`, otherwise
/// `10^((v - 160) / 32)`.
pub fn extinction(code: u8) -> f32 {
    if code == 0 {
        0.0
    } else {
        pow10((f64::from(code) - 160.0) / 32.0) as f32
    }
}

/// The fraction of light that crosses a length `length` meters of matter of
/// extinction `extinction` per meter: `T(s) = exp(-k s)` (`rendering.md`
/// section 7 item 10).
pub fn transmittance(extinction: f32, length: f32) -> f32 {
    crate::detmath::exp(-f64::from(extinction) * f64::from(length)) as f32
}

/// The transmittance below which a sheet hides what is below it:
/// `2^-16` (`rendering.md` section 7 item 11).
pub const HIDING_TRANSMITTANCE: f32 = 1.0 / 65536.0;

/// True when a sheet `thickness` meters thick, with these extinctions per
/// band, lets through less than [`HIDING_TRANSMITTANCE`] of the light in
/// every band (`rendering.md` section 7 item 11): what is below it there
/// need not be drawn.
pub fn hides(extinction: [f32; 3], thickness: f32) -> bool {
    extinction
        .iter()
        .all(|&k| transmittance(k, thickness) < HIDING_TRANSMITTANCE)
}

/// The mirror reflectance of a sheet's top at normal incidence,
/// `((r - 1) / (r + 1))^2` for the refractive index `r` (`rendering.md`
/// section 7 item 10).
pub fn mirror_reflectance(refractive_index: f32) -> f32 {
    let f = (refractive_index - 1.0) / (refractive_index + 1.0);
    f * f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SurfaceKey {
        SurfaceKey::new(7, 2, 3, 5, 6).unwrap()
    }

    fn terms(n: usize, k: usize, sign: f32) -> RhythmTerms {
        RhythmTerms {
            cos: (0..n).map(|i| sign * (i + k) as f32 * 0.125).collect(),
            sin: (0..n).map(|i| -(i as f32) * 0.25 - k as f32).collect(),
        }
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
            albedo: vec![[40, 50, 60].map(albedo_from_u8); VERTEX_COUNT],
            clarity: (0..VERTEX_COUNT)
                .map(|i| [(i % 7) as u8, (i % 11) as u8, 200])
                .collect(),
            roughness: vec![20; VERTEX_COUNT],
            temperature: vec![211.5; VERTEX_COUNT],
            rhythm_terms: (0..rhythms).map(|k| terms(RHYTHM_COUNT, k, 1.0)).collect(),
            parent_rhythm_terms: (0..rhythms)
                .map(|k| terms(PARENT_RHYTHM_COUNT, k, -1.0))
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
    fn version_3_round_trips() {
        for n in [0, 3] {
            let mut t = tile(n);
            t.albedo = (0..VERTEX_COUNT)
                .map(|i| [(i * 7 + 1) as u16, (i * 13 + 2) as u16, 65535 - i as u16])
                .collect();
            for c in [Compression::None, Compression::Zstd] {
                let b = encode_v3(&t, c);
                assert_eq!(le_u16(&b, 4), VERSION_ALBEDO_16);
                assert_eq!(le_u64(&b, 40), block_len_v(3, n) as u64);
                assert_eq!(decode(&key(), &b), Ok(Sheet::Tile(Box::new(t.clone()))));
            }
            assert_eq!(
                encode_v3(&t, Compression::None).len(),
                HEADER_LEN + RATE_LEN * n + block_len(n) + 3 * VERTEX_COUNT
            );
        }
        // A version 1 value `v` is held as `257 v`, exactly `v / 255`.
        let t = tile(1);
        let b = encode(&t, Compression::None);
        assert_eq!(le_u16(&b, 4), VERSION);
        let Ok(Sheet::Tile(d)) = decode(&key(), &b) else {
            panic!("a sheet")
        };
        assert_eq!(d.albedo[0], [40 * 257, 50 * 257, 60 * 257]);
        assert_eq!(d.albedo_at(0)[0], 40.0 / 255.0);
        // The same tile as version 3 decodes to the same value, and back.
        let v3 = encode_v3(&d, Compression::None);
        assert_eq!(decode(&key(), &v3), Ok(Sheet::Tile(d.clone())));
        assert_eq!(encode(&d, Compression::None), b);
        for v in 0..=255u8 {
            assert_eq!(albedo_to_u8(albedo_from_u8(v)), v);
            assert_eq!(albedo_ratio(albedo_from_u8(v)), f32::from(v) / 255.0);
        }
        // A version 2 tile with a block is version 1 with another number.
        let mut v2 = b.clone();
        v2[4] = 2;
        assert_eq!(decode(&key(), &v2), decode(&key(), &b));
        // Wrong block length for version 3: the version 1 length.
        let mut wrong = v3.clone();
        wrong[40..48].copy_from_slice(&(block_len(1) as u64).to_le_bytes());
        assert_eq!(
            decode(&key(), &wrong).unwrap_err().code,
            codes::SHEET_BLOCK_LENGTH
        );
    }

    #[test]
    fn ends_flag() {
        let e = encode_empty_ends(&key());
        assert_eq!(e.len(), HEADER_LEN);
        assert_eq!(le_u16(&e, 4), VERSION_ENDS);
        assert_eq!(le_u16(&e, 6), FLAG_EMPTY | FLAG_ENDS);
        assert_eq!(decode(&key(), &e), Ok(Sheet::Empty(key())));
        assert!(ends(&e));
        assert!(!ends(&encode_empty(&key())));
        assert!(!ends(&encode(&tile(0), Compression::None)));
        assert!(!ends(&e[..HEADER_LEN - 1]));
        let mut v3 = e.clone();
        v3[4] = 3;
        assert_eq!(decode(&key(), &v3), Ok(Sheet::Empty(key())));
        let mut v1 = e.clone();
        v1[4] = 1;
        assert_eq!(decode(&key(), &v1).unwrap_err().code, codes::SHEET_ENDS);
        let mut alone = e.clone();
        alone[6] = FLAG_ENDS as u8;
        assert_eq!(decode(&key(), &alone).unwrap_err().code, codes::SHEET_ENDS);
        let mut v4 = e.clone();
        v4[4] = 4;
        assert_eq!(
            decode(&key(), &v4).unwrap_err().code,
            codes::SHEET_BAD_VERSION
        );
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
        assert_eq!(t.rhythm_term(0, 3, 0), [0.375, -0.75]);
        assert_eq!(t.rhythm_term(0, 8, 8), [80.0 * 0.125, -80.0 * 0.25]);
        assert_eq!(t.parent_rhythm_term(0, 1, 1), [-6.0 * 0.125, -6.0 * 0.25]);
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
        assert_eq!(set(4, &[4]), codes::SHEET_BAD_VERSION);
        assert_eq!(set(4, &[0]), codes::SHEET_BAD_VERSION);
        assert_eq!(set(6, &[8]), codes::SHEET_RESERVED_NONZERO);
        assert_eq!(set(6, &[4]), codes::SHEET_ENDS);
        assert_eq!(set(29, &[1]), codes::SHEET_RESERVED_NONZERO);
        assert_eq!(set(20, &[9]), codes::SHEET_KEY_MISMATCH);
        assert_eq!(set(18, &[0]), codes::SHEET_STATE);
        assert_eq!(set(18, &[3]), codes::SHEET_STATE);
        assert_eq!(set(19, &[17]), codes::SHEET_RHYTHM_COUNT);
        assert_eq!(set(32, &0.0f32.to_le_bytes()), codes::SHEET_DENSITY);
        assert_eq!(set(32, &f32::NAN.to_le_bytes()), codes::SHEET_DENSITY);
        assert_eq!(
            set(36, &0.5f32.to_le_bytes()),
            codes::SHEET_REFRACTIVE_INDEX
        );
        assert_eq!(
            set(HEADER_LEN + 8, &f64::NAN.to_le_bytes()),
            codes::SHEET_RHYTHM_RATE
        );
        assert_eq!(
            set(HEADER_LEN + 8, &0.001f64.to_le_bytes()),
            codes::SHEET_RHYTHM_RATE
        );
        assert_eq!(
            set(HEADER_LEN + 8, &0.0005f64.to_le_bytes()),
            codes::SHEET_RHYTHM_RATE
        );
        assert_eq!(set(40, &[0]), codes::SHEET_BLOCK_LENGTH);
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
        let empty = encode_empty(&key());
        assert_eq!(&empty[..4], b"3GSH");
        assert!(empty[18..20] == [0, 0] && empty[28..48].iter().all(|&x| x == 0));
        for at in [18, 19, 32, 36, 40] {
            let mut m = empty.clone();
            m[at + 3 * usize::from(at >= 32)] = 1;
            assert_eq!(code(&m), codes::SHEET_EMPTY_INVALID, "{at}");
        }
    }

    /// Rhythm terms sampled from `f` at the global vertices of tile
    /// `(x, y)`: own terms every 8 vertices, parent terms every 16.
    fn sampled(x: u32, y: u32, f: &dyn Fn(f64, f64, usize) -> (f32, f32)) -> SheetTile {
        let mut t = tile(2);
        for (r, (own, parent)) in t
            .rhythm_terms
            .iter_mut()
            .zip(t.parent_rhythm_terms.iter_mut())
            .enumerate()
        {
            for (side, step, terms) in [
                (RHYTHM_SIDE, RHYTHM_STEP, own),
                (PARENT_RHYTHM_SIDE, PARENT_RHYTHM_STEP, parent),
            ] {
                for q in 0..side {
                    for p in 0..side {
                        let gi = f64::from(x * 64) + (p * step) as f64;
                        let gj = f64::from(y * 64) + (q * step) as f64;
                        let (a, b) = f(gi, gj, r);
                        terms.cos[p + side * q] = a;
                        terms.sin[p + side * q] = b;
                    }
                }
            }
        }
        t
    }

    fn wavy(i: f64, j: f64, r: usize) -> (f32, f32) {
        let r = r as f64 + 1.0;
        (
            (0.37 * i - 0.11 * j * r + 0.013 * i * j / r) as f32 * 0.01,
            (1.0 + 0.5 * j - 0.29 * i * r) as f32 * 0.003,
        )
    }

    #[test]
    fn no_rhythms_give_zero() {
        let t = tile(0);
        let phases = rhythm_phases(&t.rhythm_rates, 12345.5);
        assert_eq!(rhythm_grid(&t, &phases), [0.0; RHYTHM_COUNT]);
        assert_eq!(parent_rhythm_grid(&t, &phases), [0.0; PARENT_RHYTHM_COUNT]);
        assert_eq!(rhythm_at(&[0.0; RHYTHM_COUNT], 13, 64), 0.0);
    }

    #[test]
    fn one_rhythm_traces_its_period() {
        let mut t = tile(1);
        let w = 0.25;
        t.rhythm_rates = vec![w];
        t.rhythm_terms[0].cos = vec![2.0; RHYTHM_COUNT];
        t.rhythm_terms[0].sin = vec![0.5; RHYTHM_COUNT];
        let period = 2.0 * core::f64::consts::PI / w;
        for step in 0..=16 {
            let tt = period * f64::from(step) / 16.0;
            let phases = rhythm_phases(&t.rhythm_rates, tt);
            let (c, s) = phases[0];
            assert!((c - (w * tt).cos()).abs() < 1e-12, "{step}");
            assert!((s - (w * tt).sin()).abs() < 1e-12, "{step}");
            assert_eq!(phases[1], (0.0, 0.0));
            let want = (2.0 * c + 0.5 * s) as f32;
            let grid = rhythm_grid(&t, &phases);
            assert!(grid.iter().all(|&g| g == want));
            assert_eq!(rhythm_at(&grid, 5, 61), want);
        }
        let start = rhythm_phases(&t.rhythm_rates, 0.0)[0];
        assert_eq!(start, (1.0, 0.0));
        let late = rhythm_phases(&t.rhythm_rates, 3.0 * period)[0];
        assert!((late.0 - 1.0).abs() < 1e-12 && late.1.abs() < 1e-12);
        assert_eq!(
            rhythm_phases(&t.rhythm_rates, 1.7e9),
            rhythm_phases(&[w], 1.7e9)
        );
    }

    #[test]
    fn stored_vertices_are_exact() {
        let t = sampled(3, 5, &wavy);
        let phases = rhythm_phases(&t.rhythm_rates, 77.0);
        let grid = rhythm_grid(&t, &phases);
        let parent = parent_rhythm_grid(&t, &phases);
        for q in 0..RHYTHM_SIDE {
            for p in 0..RHYTHM_SIDE {
                let (i, j) = ((p * RHYTHM_STEP) as u32, (q * RHYTHM_STEP) as u32);
                assert_eq!(rhythm_at(&grid, i, j), grid[p + RHYTHM_SIDE * q]);
            }
        }
        for q in 0..PARENT_RHYTHM_SIDE {
            for p in 0..PARENT_RHYTHM_SIDE {
                let (i, j) = ((p * 16) as u32, (q * 16) as u32);
                let want = parent[p + PARENT_RHYTHM_SIDE * q];
                assert_eq!(parent_rhythm_at(&parent, i, j), want);
            }
        }
        // Halfway between two stored vertices is their mean.
        let mid = rhythm_at(&grid, 4, 0);
        assert!((mid - 0.5 * (grid[0] + grid[1])).abs() <= 1e-6 * grid[1].abs().max(1.0));
    }

    #[test]
    fn shared_edges_agree() {
        let phases = rhythm_phases(&[0.001, 0.002], 4321.0);
        let a = sampled(3, 5, &wavy);
        let right = sampled(4, 5, &wavy);
        let up = sampled(3, 6, &wavy);
        let (ga, gr, gu) = (
            rhythm_grid(&a, &phases),
            rhythm_grid(&right, &phases),
            rhythm_grid(&up, &phases),
        );
        let (pa, pr, pu) = (
            parent_rhythm_grid(&a, &phases),
            parent_rhythm_grid(&right, &phases),
            parent_rhythm_grid(&up, &phases),
        );
        for v in 0..=64 {
            assert_eq!(rhythm_at(&ga, 64, v), rhythm_at(&gr, 0, v), "{v}");
            assert_eq!(rhythm_at(&ga, v, 64), rhythm_at(&gu, v, 0), "{v}");
            assert_eq!(parent_rhythm_at(&pa, 64, v), parent_rhythm_at(&pr, 0, v));
            assert_eq!(parent_rhythm_at(&pa, v, 64), parent_rhythm_at(&pu, v, 0));
        }
    }

    #[test]
    fn the_stack() {
        // One sheet over the base.
        let b = below(10.0, &[]);
        assert_eq!(b, 10.0);
        assert_eq!(thickness(12.5, b, true), 2.5);
        assert_eq!(thickness(12.5, b, false), 0.0);
        // A top under the base: no matter.
        assert_eq!(thickness(9.0, b, true), 0.0);
        assert_eq!(thickness(10.0, b, true), 0.0);
        // Two sheets: the second lies on the first.
        let b2 = below(10.0, &[(true, 12.5)]);
        assert_eq!(b2, 12.5);
        assert_eq!(thickness(14.0, b2, true), 1.5);
        // A hole in the first: the second lies on the base.
        let hole = below(10.0, &[(false, 12.5)]);
        assert_eq!(hole, 10.0);
        assert_eq!(thickness(14.0, hole, true), 4.0);
        // Three sheets, the second under the base and the first.
        let b3 = below(10.0, &[(true, 12.5), (true, 8.0)]);
        assert_eq!(b3, 12.5);
        assert_eq!(thickness(13.0, b3, true), 0.5);
        let b3 = below(10.0, &[(true, 9.0), (true, 11.0)]);
        assert_eq!(b3, 11.0);
        assert_eq!(thickness(10.5, b3, true), 0.0);
        // Presence: at least one half.
        assert!(!present(0) && !present(127));
        assert!(present(128) && present(255));
    }

    #[test]
    fn clarity() {
        assert_eq!(extinction(0), 0.0);
        assert_eq!(extinction(160), 1.0);
        let lo = extinction(1);
        assert!((lo / 10f32.powf(-159.0 / 32.0) - 1.0).abs() < 1e-6, "{lo}");
        let hi = extinction(255);
        assert!((hi / 10f32.powf(95.0 / 32.0) - 1.0).abs() < 1e-6, "{hi}");
        assert!((extinction(192) - 10.0).abs() < 1e-5);
        assert_eq!(transmittance(0.0, 1.0e6), 1.0);
        assert_eq!(transmittance(3.0, 0.0), 1.0);
        assert!((transmittance(2.0, 0.5) - (-1.0f32).exp()).abs() < 1e-7);
        // Code 0 lets everything through, whatever the thickness.
        assert!(!hides([0.0; 3], 1.0e9));
        // An opaque code: two centimeters hide, one does not.
        assert!(hides([extinction(255); 3], 0.02));
        assert!(!hides([extinction(255); 3], 0.01));
        // One clear band is enough to see through.
        assert!(!hides([extinction(255), extinction(255), 0.0], 1.0e3));
        // The limit: k d = 16 ln 2 lets through exactly 2^-16.
        let d = 16.0 * core::f32::consts::LN_2;
        assert!(!hides([1.0; 3], d * 0.999));
        assert!(hides([1.0; 3], d * 1.001));
        assert_eq!(mirror_reflectance(1.0), 0.0);
        assert!((mirror_reflectance(1.5) - 0.04).abs() < 1e-7);
        assert!((mirror_reflectance(3.0) - 0.25).abs() < 1e-7);
    }
}
