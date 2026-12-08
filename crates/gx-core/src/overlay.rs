//! Overlay tiles: the material of part of a frame's surface.
//!
//! Implements `matter-format.md` section 12 (overlay tiles) and the
//! compositing formula of `rendering.md` section 7 item 6, which every
//! renderer build shares ([`composite`], `rendering.md` section 6 rule 5).
//! An overlay tile gives, per vertex, a coverage, an albedo, and a
//! roughness on the keys and vertex grid of surface tiles (section 10.1,
//! [`crate::surface`]). It changes no height and adds no matter. Overlay
//! layers (`client-compute.md` section 2.2) emit them under surface keys.
//!
//! # Layout (sections 12.2 to 12.4)
//!
//! A 32-byte header (magic `3GSO`, version 1, 2, or 3, flags EMPTY, ZSTD,
//! AGITATION, AGITATION_ONLY, and ENDS, the tile's key fields, `block_len`), then
//! the block: coverage, albedo (three bytes per vertex, long to short
//! wavelength, as section 10.3), and roughness at the [`TILE_VERTICES`]
//! squared vertices, then the same three at the parent's values at the
//! tile's even vertices, [`PARENT_VERTICES`] squared. Every value is a `u8`
//! read as `value / 255`, and every `u8` is valid. An empty tile is the
//! header alone with EMPTY set.
//!
//! # ENDS (version 3, sections 12.4 and 12.5)
//!
//! An empty tile of version 3 may also set ENDS ([`encode_empty_ends`]):
//! the layer says every tile below this one is empty too, and a client
//! never asks for them (`client-compute.md` section 2.4). ENDS is valid
//! only in version 3 and only with EMPTY (1083 otherwise); [`ends`] reads
//! the flag. A version 3 tile follows every version 2 rule.
//!
//! # Agitation (version 2, sections 12.2, 12.3, and 12.5)
//!
//! With AGITATION set (versions 2 and 3, never with EMPTY) three channels
//! follow the parent values, at the tile's vertices: agitation height
//! (`u8`, [`agitation_height`]), agitation length (`u8`,
//! [`agitation_length`]), and agitation direction (`i8 x 3`, a vector in
//! frame axes). With AGITATION_ONLY (only with AGITATION) the albedo and
//! roughness are stored but not composited. [`encode`] writes a tile
//! without agitation as version 1, byte for byte as before version 2, and a
//! tile with agitation as version 2. A version 2 tile without AGITATION
//! decodes like a version 1 tile.
//!
//! # Compositing (`rendering.md` section 7 items 6 and 13)
//!
//! [`composite`] and [`composite_material`] give the material at a vertex
//! after the shown overlays, [`composite_agitation`] the agitation of a
//! sheet at a vertex, and [`agitation_speed`] the speed the agitation
//! pattern travels at. None of them allocates.

use crate::error::{codes, ValidationError};
use crate::key::SurfaceKey;
use crate::matter::{decompress, Compression, ZSTD_LEVEL};

pub use crate::surface::{TILE_VERTICES, VERTEX_COUNT};

/// Parent values per side: the tile's even vertices `(2k, 2m)`, `k, m` in
/// 0 to 32.
pub const PARENT_VERTICES: usize = (TILE_VERTICES - 1) / 2 + 1;

/// Parent values per channel.
pub const PARENT_COUNT: usize = PARENT_VERTICES * PARENT_VERTICES;

/// Overlay tile format version of a tile without agitation, and of every
/// empty tile.
pub const VERSION: u16 = 1;

/// Overlay tile format version of a tile with agitation (section 12.2).
pub const VERSION_AGITATION: u16 = 2;

/// Overlay tile format version that adds the ENDS flag (sections 12.2 and
/// 12.4), written by [`encode_empty_ends`].
pub const VERSION_ENDS: u16 = 3;

/// Magic bytes `3GSO`.
pub const MAGIC: [u8; 4] = *b"3GSO";

/// Header length, bytes.
pub const HEADER_LEN: usize = 32;

/// Flag: no overlay in this tile.
pub const FLAG_EMPTY: u16 = 1;

/// Flag: the block is one zstd frame.
pub const FLAG_ZSTD: u16 = 2;

/// Flag (versions 2 and 3, never with EMPTY): the agitation channels follow
/// the parent values.
pub const FLAG_AGITATION: u16 = 4;

/// Flag (only with AGITATION): the albedo and roughness are stored but not
/// composited.
pub const FLAG_AGITATION_ONLY: u16 = 8;

/// Flag (version 3 only, only with EMPTY): every tile of the layer below
/// this one is empty too (section 12.4).
pub const FLAG_ENDS: u16 = 16;

/// Block length without agitation, bytes (section 12.3).
pub const BLOCK_LEN: usize = 5 * VERTEX_COUNT + 5 * PARENT_COUNT;

/// Bytes the agitation channels add to the block: height, length, and the
/// three components of the direction per vertex.
pub const AGITATION_LEN: usize = 5 * VERTEX_COUNT;

/// Block length with agitation, bytes (section 12.3).
pub const BLOCK_AGITATION_LEN: usize = BLOCK_LEN + AGITATION_LEN;

/// The agitation channels of a version 2 overlay tile (section 12.3).
/// Vertex lists are row major, `j` outer, [`VERTEX_COUNT`] values each.
/// Every value is valid. Agitation has no parent values.
#[derive(Clone, Debug, PartialEq)]
pub struct AgitationChannels {
    /// AGITATION_ONLY: the tile's albedo and roughness (and their parent
    /// values) are stored but not composited.
    pub only: bool,
    /// Agitation height code per vertex ([`agitation_height`]).
    pub height: Vec<u8>,
    /// Agitation length code per vertex ([`agitation_length`]).
    pub length: Vec<u8>,
    /// Agitation direction per vertex, a vector in frame axes: its part
    /// along the top is the direction the motion travels; a zero vector,
    /// or one with no part along the top, means no direction.
    pub direction: Vec<[i8; 3]>,
}

/// One overlay tile with a block (section 12.3). Vertex lists are row
/// major, `j` outer.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayTile {
    /// The tile.
    pub key: SurfaceKey,
    /// Coverage per vertex, `value / 255`; 0 means no contribution.
    pub coverage: Vec<u8>,
    /// Albedo per vertex in three bands, long to short wavelength.
    pub albedo: Vec<[u8; 3]>,
    /// Roughness per vertex.
    pub roughness: Vec<u8>,
    /// The parent's coverage at this tile's even vertices (at level 0 the
    /// tile's own), [`PARENT_COUNT`] values.
    pub parent_coverage: Vec<u8>,
    /// The parent's albedo at this tile's even vertices.
    pub parent_albedo: Vec<[u8; 3]>,
    /// The parent's roughness at this tile's even vertices.
    pub parent_roughness: Vec<u8>,
    /// The agitation channels (version 2 with AGITATION), boxed, or
    /// `None`: then the agitation height is 0 at every vertex.
    pub agitation: Option<Box<AgitationChannels>>,
}

impl OverlayTile {
    /// False for an AGITATION_ONLY tile, whose albedo and roughness leave
    /// the material alone; true otherwise.
    pub fn composites_material(&self) -> bool {
        !self.agitation.as_ref().is_some_and(|a| a.only)
    }

    /// The material sample at vertex `n` (row major, `j` outer) for
    /// [`composite`].
    pub fn sample(&self, n: usize) -> OverlaySample {
        let a = self.albedo[n];
        (
            unit(self.coverage[n]),
            [unit(a[0]), unit(a[1]), unit(a[2])],
            unit(self.roughness[n]),
        )
    }

    /// The agitation sample at vertex `n` (row major, `j` outer) for
    /// [`composite_agitation`]: the coverage, and the agitation when the
    /// tile carries it.
    pub fn agitation_sample(&self, n: usize) -> AgitationSample {
        AgitationSample {
            coverage: unit(self.coverage[n]),
            agitation: self.agitation.as_ref().map(|g| {
                let d = g.direction[n];
                Agitation {
                    height: agitation_height(g.height[n]),
                    length: agitation_length(g.length[n]),
                    direction: [f32::from(d[0]), f32::from(d[1]), f32::from(d[2])],
                }
            }),
        }
    }
}

/// A decoded overlay tile: an overlay, or none.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    /// No overlay in this tile (section 12.4).
    Empty(SurfaceKey),
    /// An overlay.
    Tile(OverlayTile),
}

/// True when `bytes` start with the overlay magic `3GSO`: the dispatch
/// between the two kinds of tile under a surface key.
pub fn is_overlay(bytes: &[u8]) -> bool {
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

fn header(key: &SurfaceKey, version: u16, flags: u16, block_len: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(HEADER_LEN);
    h.extend_from_slice(&MAGIC);
    h.extend_from_slice(&version.to_le_bytes());
    h.extend_from_slice(&flags.to_le_bytes());
    h.extend_from_slice(&key.frame_id.to_le_bytes());
    h.push(key.face);
    h.push(key.level);
    h.extend_from_slice(&0u16.to_le_bytes());
    h.extend_from_slice(&key.x.to_le_bytes());
    h.extend_from_slice(&key.y.to_le_bytes());
    h.extend_from_slice(&block_len.to_le_bytes());
    debug_assert_eq!(h.len(), HEADER_LEN);
    h
}

/// The bytes of an empty overlay tile (section 12.4).
pub fn encode_empty(key: &SurfaceKey) -> Vec<u8> {
    header(key, VERSION, FLAG_EMPTY, 0)
}

/// The bytes of an empty overlay tile of version 3 flagged ENDS (section
/// 12.4): the header alone with EMPTY and ENDS set. The layer says every
/// tile below `key` is empty too.
pub fn encode_empty_ends(key: &SurfaceKey) -> Vec<u8> {
    header(key, VERSION_ENDS, FLAG_EMPTY | FLAG_ENDS, 0)
}

/// True when `bytes` carry the ENDS flag (section 12.4). Reads the header
/// alone (the length, the magic, and the flag bit) and is meant for bytes
/// that have been validated: then it is true exactly for a valid empty
/// tile of version 3 flagged ENDS.
pub fn ends(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_LEN && is_overlay(bytes) && le_u16(bytes, 6) & FLAG_ENDS != 0
}

/// The bytes of `tile` (sections 12.2 and 12.3), the block compressed at
/// [`ZSTD_LEVEL`] or not: version 1 without agitation, version 2 with
/// AGITATION (and AGITATION_ONLY when set) with it.
///
/// # Panics
///
/// Panics if a channel has the wrong length.
pub fn encode(tile: &OverlayTile, compression: Compression) -> Vec<u8> {
    assert_eq!(tile.coverage.len(), VERTEX_COUNT);
    assert_eq!(tile.albedo.len(), VERTEX_COUNT);
    assert_eq!(tile.roughness.len(), VERTEX_COUNT);
    assert_eq!(tile.parent_coverage.len(), PARENT_COUNT);
    assert_eq!(tile.parent_albedo.len(), PARENT_COUNT);
    assert_eq!(tile.parent_roughness.len(), PARENT_COUNT);
    let (version, mut flags, len) = match &tile.agitation {
        None => (VERSION, 0, BLOCK_LEN),
        Some(g) => {
            assert_eq!(g.height.len(), VERTEX_COUNT);
            assert_eq!(g.length.len(), VERTEX_COUNT);
            assert_eq!(g.direction.len(), VERTEX_COUNT);
            let only = if g.only { FLAG_AGITATION_ONLY } else { 0 };
            (
                VERSION_AGITATION,
                FLAG_AGITATION | only,
                BLOCK_AGITATION_LEN,
            )
        }
    };
    let mut block = Vec::with_capacity(len);
    block.extend_from_slice(&tile.coverage);
    block.extend(tile.albedo.iter().flatten());
    block.extend_from_slice(&tile.roughness);
    block.extend_from_slice(&tile.parent_coverage);
    block.extend(tile.parent_albedo.iter().flatten());
    block.extend_from_slice(&tile.parent_roughness);
    if let Some(g) = &tile.agitation {
        block.extend_from_slice(&g.height);
        block.extend_from_slice(&g.length);
        block.extend(g.direction.iter().flatten().map(|&v| v as u8));
    }
    debug_assert_eq!(block.len(), len);
    let payload = match compression {
        Compression::None => block,
        Compression::Zstd => {
            flags |= FLAG_ZSTD;
            zstd::bulk::compress(&block, ZSTD_LEVEL).expect("zstd compresses in memory")
        }
    };
    let mut out = header(&tile.key, version, flags, len as u32);
    out.extend_from_slice(&payload);
    out
}

/// Checks `bytes` against `key` (section 12.5); the first failing rule.
pub fn validate(key: &SurfaceKey, bytes: &[u8]) -> Result<(), ValidationError> {
    decode(key, bytes).map(|_| ())
}

/// Decodes and validates `bytes` submitted under `key` (section 12.5):
/// length, magic, version (1, 2, or 3), reserved fields and flag bits, ENDS
/// (only in version 3 and only with EMPTY, 1083), the agitation flags
/// (AGITATION_ONLY only with AGITATION, 1081; AGITATION never with EMPTY,
/// 1082), key fields, then the EMPTY rules or the block length with or
/// without the agitation channels and the zstd frame (codes 1051 to 1057).
/// In version 1 the AGITATION and AGITATION_ONLY bits are unknown flag bits
/// (1054). A tile flagged ENDS decodes as [`Overlay::Empty`], as a plain
/// empty tile does.
pub fn decode(key: &SurfaceKey, bytes: &[u8]) -> Result<Overlay, ValidationError> {
    let err = |code, reason: String| Err(ValidationError::new(code, reason));
    if bytes.len() < HEADER_LEN {
        return err(
            codes::OVERLAY_TOO_SHORT,
            format!("{} bytes, the header alone is {HEADER_LEN}", bytes.len()),
        );
    }
    if bytes[0..4] != MAGIC {
        return err(codes::OVERLAY_BAD_MAGIC, "magic is not 3GSO".into());
    }
    let version = le_u16(bytes, 4);
    if !(VERSION..=VERSION_ENDS).contains(&version) {
        return err(
            codes::OVERLAY_BAD_VERSION,
            format!("format_version: {version}, this library reads 1, 2, and 3"),
        );
    }
    let flags = le_u16(bytes, 6);
    let known = if version == VERSION {
        FLAG_EMPTY | FLAG_ZSTD | FLAG_ENDS
    } else {
        FLAG_EMPTY | FLAG_ZSTD | FLAG_AGITATION | FLAG_AGITATION_ONLY | FLAG_ENDS
    };
    if flags & !known != 0 || le_u16(bytes, 18) != 0 {
        return err(
            codes::OVERLAY_RESERVED_NONZERO,
            format!("reserved field or flag bit set for version {version}"),
        );
    }
    if flags & FLAG_ENDS != 0 && (version < VERSION_ENDS || flags & FLAG_EMPTY == 0) {
        return err(
            codes::OVERLAY_ENDS,
            format!("ENDS is set on a tile of version {version} or without EMPTY"),
        );
    }
    let agitation = flags & FLAG_AGITATION != 0;
    if flags & FLAG_AGITATION_ONLY != 0 && !agitation {
        return err(
            codes::OVERLAY_AGITATION_ONLY_ALONE,
            "AGITATION_ONLY is set without AGITATION".into(),
        );
    }
    if agitation && flags & FLAG_EMPTY != 0 {
        return err(
            codes::OVERLAY_AGITATION_EMPTY,
            "AGITATION is set on an EMPTY tile".into(),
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
            codes::OVERLAY_KEY_MISMATCH,
            format!("header names {found:?}, the key is {key}"),
        );
    }
    let block_len = le_u32(bytes, 28);
    if flags & FLAG_EMPTY != 0 {
        if flags & FLAG_ZSTD != 0 || block_len != 0 || bytes.len() != HEADER_LEN {
            return err(
                codes::OVERLAY_EMPTY_INVALID,
                "an empty overlay tile has no ZSTD flag, block_len 0, and nothing after the header"
                    .into(),
            );
        }
        return Ok(Overlay::Empty(*key));
    }
    let len = if agitation {
        BLOCK_AGITATION_LEN
    } else {
        BLOCK_LEN
    };
    if block_len as usize != len {
        return err(
            codes::OVERLAY_BLOCK_LENGTH,
            format!("block_len {block_len}, the block is {len}"),
        );
    }
    let payload = &bytes[HEADER_LEN..];
    let block = if flags & FLAG_ZSTD != 0 {
        decompress(payload, len)
            .map_err(|e| ValidationError::new(codes::OVERLAY_BLOCK_LENGTH, e.reason))?
    } else {
        if payload.len() != len {
            return err(
                codes::OVERLAY_BLOCK_LENGTH,
                format!(
                    "{} bytes after the header, the block is {len}",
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
    let coverage = take(VERTEX_COUNT).to_vec();
    let albedo = take(3 * VERTEX_COUNT).as_chunks::<3>().0.to_vec();
    let roughness = take(VERTEX_COUNT).to_vec();
    let parent_coverage = take(PARENT_COUNT).to_vec();
    let parent_albedo = take(3 * PARENT_COUNT).as_chunks::<3>().0.to_vec();
    let parent_roughness = take(PARENT_COUNT).to_vec();
    let agitation = agitation.then(|| {
        Box::new(AgitationChannels {
            only: flags & FLAG_AGITATION_ONLY != 0,
            height: take(VERTEX_COUNT).to_vec(),
            length: take(VERTEX_COUNT).to_vec(),
            direction: take(3 * VERTEX_COUNT)
                .as_chunks::<3>()
                .0
                .iter()
                .map(|d| d.map(|v| v as i8))
                .collect(),
        })
    });
    Ok(Overlay::Tile(OverlayTile {
        key: *key,
        coverage,
        albedo,
        roughness,
        parent_coverage,
        parent_albedo,
        parent_roughness,
        agitation,
    }))
}

/// One overlay's values at one vertex for [`composite`]: coverage, albedo
/// in three bands, and roughness, each `value / 255` or any value in 0 to 1.
pub type OverlaySample = (f32, [f32; 3], f32);

/// The material at one vertex after the shown overlays, in layer order
/// (`rendering.md` section 7 item 6): starting from the surface tile's
/// albedo `a` and roughness `r`, each overlay with coverage `c`, albedo
/// `a_o`, and roughness `r_o` gives `a = (1 - c) a + c a_o` and
/// `r = (1 - c) r + c r_o`. The same applies at the parent values. Every
/// renderer build calls this one function (`rendering.md` section 6 rule 5).
pub fn composite(
    base_albedo: [f32; 3],
    base_roughness: f32,
    overlays: &[OverlaySample],
) -> ([f32; 3], f32) {
    composite_iter(base_albedo, base_roughness, overlays.iter().copied())
}

/// [`composite`] over overlays that may leave the material alone: each
/// entry is a sample and whether its tile composites material
/// ([`OverlayTile::composites_material`]). An entry with `false` (an
/// AGITATION_ONLY tile, `rendering.md` section 7 item 13) is skipped: its
/// albedo and roughness leave the result alone.
pub fn composite_material(
    base_albedo: [f32; 3],
    base_roughness: f32,
    overlays: &[(OverlaySample, bool)],
) -> ([f32; 3], f32) {
    composite_iter(
        base_albedo,
        base_roughness,
        overlays.iter().filter(|o| o.1).map(|o| o.0),
    )
}

fn composite_iter(
    base_albedo: [f32; 3],
    base_roughness: f32,
    overlays: impl Iterator<Item = OverlaySample>,
) -> ([f32; 3], f32) {
    let mut a = base_albedo;
    let mut r = base_roughness;
    for (c, a_o, r_o) in overlays {
        for k in 0..3 {
            a[k] = (1.0 - c) * a[k] + c * a_o[k];
        }
        r = (1.0 - c) * r + c * r_o;
    }
    (a, r)
}

/// The agitation at one vertex: how much a fluid sheet's top moves about
/// its stored height, as statistics (section 12.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agitation {
    /// Root mean square distance the top moves from its stored height,
    /// meters.
    pub height: f32,
    /// Length over which the motion repeats, meters; 0 when no overlay
    /// carries agitation there.
    pub length: f32,
    /// Direction in frame axes, any scale: its part along the top is the
    /// direction the motion travels. Zero means no direction.
    pub direction: [f32; 3],
}

impl Agitation {
    /// No agitation: height 0, length 0, no direction.
    pub const NONE: Agitation = Agitation {
        height: 0.0,
        length: 0.0,
        direction: [0.0; 3],
    };
}

/// One overlay's values at one vertex for [`composite_agitation`]: its
/// coverage (0 to 1) and its agitation, `None` for an overlay that carries
/// none (its agitation height counts as 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgitationSample {
    /// Coverage, 0 to 1.
    pub coverage: f32,
    /// The overlay's agitation at the vertex, or `None`.
    pub agitation: Option<Agitation>,
}

/// The agitation of a sheet at one vertex after the shown overlays that
/// target it, in layer order (`rendering.md` section 7 item 13): starting
/// from height 0, each overlay with coverage `c` gives
/// `h = (1 - c) h + c h_o`, `h_o` its agitation height, 0 when it carries
/// none; the length and direction are those of the last overlay that
/// carries agitation with coverage above 0, or 0 and no direction when
/// none does. Agitation acts only on fluid sheets: the caller ignores it
/// elsewhere.
pub fn composite_agitation(samples: &[AgitationSample]) -> Agitation {
    let mut out = Agitation::NONE;
    for s in samples {
        let c = s.coverage;
        let h_o = s.agitation.map_or(0.0, |g| g.height);
        out.height = (1.0 - c) * out.height + c * h_o;
        if let Some(g) = s.agitation {
            if c > 0.0 {
                out.length = g.length;
                out.direction = g.direction;
            }
        }
    }
    out
}

/// `ln 10`.
const LN_10: f64 = core::f64::consts::LN_10;

/// `10^x` with the library's deterministic math.
fn pow10(x: f64) -> f64 {
    crate::detmath::exp(x * LN_10)
}

/// The agitation height of code `v`, meters (section 12.3): the root mean
/// square distance the top moves from its stored height, 0 for `v = 0` and
/// `10^((v - 200) / 50)` otherwise.
pub fn agitation_height(code: u8) -> f32 {
    if code == 0 {
        0.0
    } else {
        pow10((f64::from(code) - 200.0) / 50.0) as f32
    }
}

/// The agitation length of code `v`, meters (section 12.3): the length over
/// which the motion repeats, `10^((v - 50) / 50)`, with `v = 0` read as
/// `v = 1`.
pub fn agitation_length(code: u8) -> f32 {
    let v = f64::from(code.max(1));
    pow10((v - 50.0) / 50.0) as f32
}

/// The speed, meters per second, at which an agitation pattern of length
/// `length` meters travels under a gravity of magnitude `g` meters per
/// second squared: `sqrt(g L / (2 pi))`, the law for motion on the top of a
/// deep fluid (`rendering.md` section 7 item 13).
pub fn agitation_speed(g: f64, length: f64) -> f64 {
    (g * length / (2.0 * core::f64::consts::PI)).sqrt()
}

/// A stored `u8` value as `value / 255`.
pub fn unit(v: u8) -> f32 {
    f32::from(v) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SurfaceKey {
        SurfaceKey::new(7, 2, 3, 5, 6).unwrap()
    }

    fn tile() -> OverlayTile {
        OverlayTile {
            key: key(),
            coverage: (0..VERTEX_COUNT).map(|i| (i % 256) as u8).collect(),
            albedo: (0..VERTEX_COUNT)
                .map(|i| [i as u8, (i / 3) as u8, (i / 7) as u8])
                .collect(),
            roughness: vec![200; VERTEX_COUNT],
            parent_coverage: vec![255; PARENT_COUNT],
            parent_albedo: vec![[10, 20, 30]; PARENT_COUNT],
            parent_roughness: (0..PARENT_COUNT).map(|i| (i % 7) as u8).collect(),
            agitation: None,
        }
    }

    fn agitated(only: bool) -> OverlayTile {
        OverlayTile {
            agitation: Some(Box::new(AgitationChannels {
                only,
                height: (0..VERTEX_COUNT).map(|i| (i % 251) as u8).collect(),
                length: (0..VERTEX_COUNT).map(|i| (i % 13) as u8).collect(),
                direction: (0..VERTEX_COUNT)
                    .map(|i| [(i % 256) as u8 as i8, -100, (i % 3) as i8])
                    .collect(),
            })),
            ..tile()
        }
    }

    #[test]
    fn round_trips() {
        let t = tile();
        for c in [Compression::None, Compression::Zstd] {
            let b = encode(&t, c);
            assert_eq!(decode(&key(), &b), Ok(Overlay::Tile(t.clone())));
        }
        assert_eq!(encode(&t, Compression::None).len(), HEADER_LEN + BLOCK_LEN);
        let e = encode_empty(&key());
        assert_eq!(e.len(), HEADER_LEN);
        assert_eq!(decode(&key(), &e), Ok(Overlay::Empty(key())));
        assert!(is_overlay(&e));
    }

    #[test]
    fn ends_flag() {
        let e = encode_empty_ends(&key());
        assert_eq!(e.len(), HEADER_LEN);
        assert_eq!(le_u16(&e, 4), VERSION_ENDS);
        assert_eq!(le_u16(&e, 6), FLAG_EMPTY | FLAG_ENDS);
        assert_eq!(decode(&key(), &e), Ok(Overlay::Empty(key())));
        assert!(ends(&e));
        assert!(!ends(&encode_empty(&key())));
        assert!(!ends(&encode(&tile(), Compression::None)));
        assert!(!ends(&e[..HEADER_LEN - 1]));
        let code = |b: &[u8]| decode(&key(), b).unwrap_err().code;
        for v in [1u8, 2] {
            let mut m = e.clone();
            m[4] = v;
            assert_eq!(code(&m), codes::OVERLAY_ENDS, "{v}");
        }
        let mut alone = e.clone();
        alone[6] = FLAG_ENDS as u8;
        assert_eq!(code(&alone), codes::OVERLAY_ENDS);
        let mut v4 = e.clone();
        v4[4] = 4;
        assert_eq!(code(&v4), codes::OVERLAY_BAD_VERSION);
        // A version 3 tile follows every version 2 rule.
        let mut a = encode(&agitated(false), Compression::None);
        a[4] = 3;
        assert!(matches!(decode(&key(), &a), Ok(Overlay::Tile(_))));
        a[6] |= FLAG_ENDS as u8;
        assert_eq!(code(&a), codes::OVERLAY_ENDS);
        let mut p = encode_empty(&key());
        p[4] = 3;
        assert_eq!(decode(&key(), &p), Ok(Overlay::Empty(key())));
        p[6] |= FLAG_AGITATION as u8;
        assert_eq!(code(&p), codes::OVERLAY_AGITATION_EMPTY);
    }

    #[test]
    fn rules() {
        let b = encode(&tile(), Compression::None);
        let code = |b: &[u8]| decode(&key(), b).unwrap_err().code;
        assert_eq!(code(&b[..31]), codes::OVERLAY_TOO_SHORT);
        let mut m = b.clone();
        m[3] = b'F';
        assert_eq!(code(&m), codes::OVERLAY_BAD_MAGIC);
        let mut m = b.clone();
        m[4] = 4;
        assert_eq!(code(&m), codes::OVERLAY_BAD_VERSION);
        let mut m = b.clone();
        m[4] = 0;
        assert_eq!(code(&m), codes::OVERLAY_BAD_VERSION);
        let mut m = b.clone();
        m[18] = 1;
        assert_eq!(code(&m), codes::OVERLAY_RESERVED_NONZERO);
        let mut m = b.clone();
        m[20] = 9;
        assert_eq!(code(&m), codes::OVERLAY_KEY_MISMATCH);
        let mut m = encode_empty(&key());
        m.push(0);
        assert_eq!(code(&m), codes::OVERLAY_EMPTY_INVALID);
        assert_eq!(code(&b[..b.len() - 1]), codes::OVERLAY_BLOCK_LENGTH);
    }

    #[test]
    fn coverage_zero_changes_nothing() {
        let base = ([0.3, 0.4, 0.5], 0.6);
        let got = composite(base.0, base.1, &[(0.0, [1.0, 1.0, 1.0], 1.0)]);
        assert_eq!(got, base);
    }

    #[test]
    fn coverage_one_replaces() {
        let got = composite([0.3, 0.4, 0.5], 0.6, &[(1.0, [0.1, 0.2, 0.7], 0.25)]);
        assert_eq!(got, ([0.1, 0.2, 0.7], 0.25));
    }

    #[test]
    fn order_matters() {
        let x = (1.0, [0.2, 0.2, 0.2], 0.2);
        let y = (0.5, [0.8, 0.8, 0.8], 0.8);
        let xy = composite([0.0; 3], 0.0, &[x, y]);
        let yx = composite([0.0; 3], 0.0, &[y, x]);
        assert_eq!(xy, ([0.5; 3], 0.5));
        assert_eq!(yx, ([0.2; 3], 0.2));
    }

    #[test]
    fn two_partial_overlays() {
        let got = composite(
            [1.0, 0.0, 0.5],
            1.0,
            &[(0.5, [0.0, 1.0, 0.5], 0.0), (0.25, [1.0, 1.0, 1.0], 1.0)],
        );
        // First: a = (0.5, 0.5, 0.5), r = 0.5. Second: 0.75 a + 0.25.
        assert_eq!(got, ([0.625, 0.625, 0.625], 0.625));
        assert_eq!(unit(255), 1.0);
        assert_eq!(unit(0), 0.0);
    }

    #[test]
    fn without_agitation_stays_version_1() {
        let b = encode(&tile(), Compression::None);
        assert_eq!(le_u16(&b, 4), 1);
        assert_eq!(le_u16(&b, 6), 0);
        assert_eq!(b.len(), HEADER_LEN + BLOCK_LEN);
        // A version 2 tile without AGITATION reads as the same tile.
        let mut v2 = b.clone();
        v2[4] = 2;
        assert_eq!(decode(&key(), &v2), Ok(Overlay::Tile(tile())));
        let mut v2 = encode_empty(&key());
        v2[4] = 2;
        assert_eq!(decode(&key(), &v2), Ok(Overlay::Empty(key())));
        assert!(tile().composites_material());
    }

    #[test]
    fn agitation_round_trips() {
        for only in [false, true] {
            let t = agitated(only);
            for c in [Compression::None, Compression::Zstd] {
                let b = encode(&t, c);
                assert_eq!(le_u16(&b, 4), 2);
                let want = FLAG_AGITATION
                    | if only { FLAG_AGITATION_ONLY } else { 0 }
                    | if c == Compression::Zstd { FLAG_ZSTD } else { 0 };
                assert_eq!(le_u16(&b, 6), want);
                assert_eq!(le_u32(&b, 28) as usize, BLOCK_AGITATION_LEN);
                assert_eq!(decode(&key(), &b), Ok(Overlay::Tile(t.clone())));
            }
            assert_eq!(t.composites_material(), !only);
            let raw = encode(&t, Compression::None);
            assert_eq!(raw.len(), HEADER_LEN + BLOCK_AGITATION_LEN);
            // The direction is stored as i8: -100 is byte 156.
            assert_eq!(raw[HEADER_LEN + BLOCK_LEN + 2 * VERTEX_COUNT + 1], 156);
        }
    }

    #[test]
    fn agitation_rules() {
        let code = |b: &[u8]| decode(&key(), b).unwrap_err().code;
        let set_flags = |b: &[u8], f: u16| {
            let mut m = b.to_vec();
            m[6..8].copy_from_slice(&f.to_le_bytes());
            m
        };
        let plain = encode(&tile(), Compression::None);
        let ag = encode(&agitated(false), Compression::None);
        let empty = encode_empty(&key());
        // Version 1 knows no agitation bits.
        assert_eq!(
            code(&set_flags(&plain, FLAG_AGITATION)),
            codes::OVERLAY_RESERVED_NONZERO
        );
        let mut v1 = ag.clone();
        v1[4] = 1;
        assert_eq!(code(&v1), codes::OVERLAY_RESERVED_NONZERO);
        assert_eq!(
            code(&set_flags(&ag, 32 | 4)),
            codes::OVERLAY_RESERVED_NONZERO
        );
        // AGITATION_ONLY needs AGITATION.
        let mut alone = set_flags(&plain, FLAG_AGITATION_ONLY);
        alone[4] = 2;
        assert_eq!(code(&alone), codes::OVERLAY_AGITATION_ONLY_ALONE);
        // AGITATION never with EMPTY.
        let mut e = set_flags(&empty, FLAG_EMPTY | FLAG_AGITATION);
        e[4] = 2;
        assert_eq!(code(&e), codes::OVERLAY_AGITATION_EMPTY);
        // The block length follows the flag.
        let mut short = plain.clone();
        short[4] = 2;
        let short = set_flags(&short, FLAG_AGITATION);
        assert_eq!(code(&short), codes::OVERLAY_BLOCK_LENGTH);
        let no_flag = set_flags(&ag, 0);
        assert_eq!(code(&no_flag), codes::OVERLAY_BLOCK_LENGTH);
        assert_eq!(code(&ag[..ag.len() - 1]), codes::OVERLAY_BLOCK_LENGTH);
    }

    #[test]
    fn agitation_codes() {
        assert_eq!(agitation_height(0), 0.0);
        assert_eq!(agitation_height(200), 1.0);
        assert!((agitation_height(250) - 10.0).abs() < 1e-5);
        assert!((agitation_height(1) / 10f32.powf(-199.0 / 50.0) - 1.0).abs() < 1e-6);
        assert!((agitation_height(255) / 10f32.powf(55.0 / 50.0) - 1.0).abs() < 1e-6);
        assert_eq!(agitation_length(50), 1.0);
        assert_eq!(agitation_length(0), agitation_length(1));
        assert!((agitation_length(1) / 10f32.powf(-49.0 / 50.0) - 1.0).abs() < 1e-6);
        assert!((agitation_length(255) / 10f32.powf(205.0 / 50.0) - 1.0).abs() < 1e-6);
        assert!((agitation_length(100) - 10.0).abs() < 1e-5);
        // sqrt(g L / 2 pi): L = 2 pi m under g = 4 m/s^2 travels at 2 m/s.
        let s = agitation_speed(4.0, 2.0 * core::f64::consts::PI);
        assert!((s - 2.0).abs() < 1e-15);
        assert_eq!(agitation_speed(3.0, 0.0), 0.0);
    }

    fn ag(coverage: f32, height: f32, length: f32, d: f32) -> AgitationSample {
        AgitationSample {
            coverage,
            agitation: Some(Agitation {
                height,
                length,
                direction: [d, 0.0, 0.0],
            }),
        }
    }

    #[test]
    fn agitation_composites() {
        assert_eq!(composite_agitation(&[]), Agitation::NONE);
        let calm = AgitationSample {
            coverage: 0.5,
            agitation: None,
        };
        // One full overlay gives its own.
        let a = ag(1.0, 2.0, 30.0, 1.0);
        assert_eq!(composite_agitation(&[a]), a.agitation.unwrap());
        // An overlay without agitation halves the height and keeps the
        // length and direction.
        let got = composite_agitation(&[a, calm]);
        assert_eq!(
            got,
            Agitation {
                height: 1.0,
                length: 30.0,
                direction: [1.0, 0.0, 0.0]
            }
        );
        // The last carrier with coverage above 0 gives length and
        // direction; a later carrier with coverage 0 does not.
        let b = ag(0.25, 6.0, 5.0, -1.0);
        let got = composite_agitation(&[a, b, ag(0.0, 9.0, 99.0, 7.0)]);
        assert_eq!(got.height, 0.75 * 2.0 + 0.25 * 6.0);
        assert_eq!((got.length, got.direction), (5.0, [-1.0, 0.0, 0.0]));
        // Order matters for the height as for the material.
        let got = composite_agitation(&[b, a]);
        assert_eq!(got.height, 2.0);
        assert_eq!(got.length, 30.0);
        // Coverage 0 everywhere: no agitation.
        assert_eq!(
            composite_agitation(&[ag(0.0, 5.0, 5.0, 1.0)]),
            Agitation::NONE
        );
    }

    #[test]
    fn agitation_only_leaves_the_material() {
        let only = agitated(true);
        let both = agitated(false);
        let base = ([0.3, 0.4, 0.5], 0.6);
        let n = 255;
        assert_eq!(only.sample(n).0, 1.0);
        let got = composite_material(
            base.0,
            base.1,
            &[(only.sample(n), only.composites_material())],
        );
        assert_eq!(got, base);
        let got = composite_material(
            base.0,
            base.1,
            &[(both.sample(n), both.composites_material())],
        );
        assert_eq!(got, composite(base.0, base.1, &[both.sample(n)]));
        assert_ne!(got, base);
        let s = only.agitation_sample(n);
        assert_eq!(s.coverage, 1.0);
        let g = s.agitation.unwrap();
        assert_eq!(g.height, agitation_height(255 % 251));
        assert_eq!(g.length, agitation_length((255 % 13) as u8));
        assert_eq!(g.direction, [-1.0, -100.0, 0.0]);
        assert_eq!(tile().agitation_sample(n).agitation, None);
    }
}
