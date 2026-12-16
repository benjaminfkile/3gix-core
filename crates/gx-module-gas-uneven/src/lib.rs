//! A tiny example module for a sheet layer: a gas that differs from place
//! to place, for tests.
//!
//! Implements `client-compute.md` section 4 (module ABI v1) for a layer
//! with `sheet` true (`client-compute.md` section 2.2) that answers surface
//! keys with gas tiles (`matter-format.md` section 14). Every value is made
//! up: the module is a fixture of the runtime and stands for no matter.
//!
//! - For a surface key of level 0 to [`DEEPEST`] of any frame (a layer's
//!   config decides which frames it is attached to) it returns a gas tile
//!   ([`gas_tile`]) with the [`HEIGHTS`] and the density [`density`] at
//!   every vertex: a fall with height ([`profile`]) times a smooth weight
//!   of the vertex direction ([`weight`]), densest toward the frame's `+x`
//!   axis and 0 where the direction's `x` is at most [`EDGE_X`], so the
//!   gas has an edge. The last height holds density 0, so the straight
//!   line rule between heights (section 14.3) is met too. The attenuation
//!   is the same in every band, the albedo below 1, and `forward`
//!   [`FORWARD`]. A tile's vertices are directions its parent's vertices
//!   share, so a tile agrees with its parent wherever they meet.
//! - A tile with density 0 at every vertex is the empty gas tile, flagged
//!   ENDS (section 14.6) where the key's whole square, with a margin of
//!   one quad of the key's level, lies where the weight is 0 ([`ends`]).
//!   Every key deeper than [`DEEPEST`] is the empty tile flagged ENDS.
//! - For a cell key it returns the empty section of the cell under a root
//!   extent of [`ROOT_EXTENT`], for `registry` the empty registry, and for a
//!   frame key the empty frame record. It declares no frames.
//!
//! It reads no sources. Its top lies below the top of
//! `crates/gx-module-gas`, so the two gases share the space under it
//! (section 14.5). Build it for `wasm32-unknown-unknown` to get the module.

use gx_core::detmath;
use gx_core::frame_record::{self, FrameRecord};
use gx_core::gas::{self, GasTile, TILE_VERTICES, VERTEX_COUNT};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::{self, Compression, Section};
use gx_core::registry::{self, Registry};
use gx_core::surface::{face_coord, vertex_direction, TILE_QUADS};
use gx_core::units::Meters;
use gx_module_guest::{gx_module, Module, Request, Tiles};

/// The example uneven gas module.
pub struct UnevenGasModule;

/// Edge of the root cube the empty sections are placed under, meters.
pub const ROOT_EXTENT: f64 = 2.0e7;

/// The deepest level with gas tiles; every deeper key is empty with ENDS.
pub const DEEPEST: u8 = 2;

/// The heights, meters above the reference ellipsoid, strictly ascending.
pub const HEIGHTS: [f32; 9] = [-2.0e3, 0.0, 1.0e3, 2.0e3, 3.5e3, 5.0e3, 7.0e3, 9.0e3, 1.2e4];

/// The density at height 0 where the weight is 1, kilograms per cubic
/// meter.
pub const DENSITY_0: f64 = 0.02;

/// The distance over which the density falls by `e`, meters.
pub const SCALE: f64 = 2.5e3;

/// The weight is 0 where the direction's `x` is at most this.
pub const EDGE_X: f64 = -0.3;

/// Mass attenuation, the same in every band, square meters per kilogram.
pub const ATTENUATION: [f32; 3] = [4.0e-3, 4.0e-3, 4.0e-3];

/// The share of the extinction that is scattering, per band: the gas
/// absorbs the rest.
pub const ALBEDO: [f32; 3] = [0.75, 0.75, 0.75];

/// The number `g` of the scattering law (section 14.4).
pub const FORWARD: f32 = 0.7;

/// The temperature the gas radiates at, kelvin.
pub const TEMPERATURE: f32 = 235.0;

/// The density at height index `k` where the weight is 1, kilograms per
/// cubic meter: [`DENSITY_0`] `exp(-h / SCALE)` at every height but the
/// last, and 0 at the last. [`detmath::exp`] only.
pub fn profile(k: usize) -> f64 {
    if k + 1 == HEIGHTS.len() {
        0.0
    } else {
        DENSITY_0 * detmath::exp(-f64::from(HEIGHTS[k]) / SCALE)
    }
}

/// The weight at the unit direction `d` (frame axes), 0 to 1: `s^2` with
/// `s = (d.x - EDGE_X) / (1 - EDGE_X)` held to 0 to 1, so it is 0 where
/// `d.x` is at most [`EDGE_X`] and rises smoothly from there to 1 on the
/// `+x` axis. Only `-`, `*`, and `/`.
pub fn weight(d: [f64; 3]) -> f64 {
    let s = ((d[0] - EDGE_X) / (1.0 - EDGE_X)).clamp(0.0, 1.0);
    s * s
}

/// The density at height index `k` and the unit direction `d`: the
/// [`profile`] times the [`weight`], as `f32`.
pub fn density(k: usize, d: [f64; 3]) -> f32 {
    (profile(k) * weight(d)) as f32
}

/// True when the module answers `key` with an empty tile flagged ENDS:
/// the key is deeper than [`DEEPEST`], or the largest `x` of any direction
/// through the key's square, widened by one quad of the key's level on
/// every side (vertices `-1` to `65`), is below [`EDGE_X`], so the weight
/// is 0 at every vertex of this tile and of every tile below it. With
/// `p = n + s u + t v` on the face (`surface::face_axes`), `p.x` is 1 on
/// face 0, -1 on face 1, `-s` on face 2, and `s` on faces 3 to 5, and
/// `d.x = p.x / sqrt(1 + s^2 + t^2)`. Only `+`, `*`, `/`, and `sqrt`.
pub fn ends(key: &SurfaceKey) -> bool {
    if key.level > DEEPEST {
        return true;
    }
    let range = |t: u32| {
        let lo = face_coord(key.level, t, -1);
        let hi = face_coord(key.level, t, TILE_QUADS as i64 + 1);
        let min = if lo <= 0.0 && hi >= 0.0 {
            0.0
        } else {
            lo.abs().min(hi.abs())
        };
        (lo, hi, min, lo.abs().max(hi.abs()))
    };
    let (s_lo, s_hi, s_min, s_max) = range(key.x);
    let (_, _, t_min, t_max) = range(key.y);
    let x_max = match key.face {
        0 => 1.0 / (1.0 + s_min * s_min + t_min * t_min).sqrt(),
        1 => -1.0 / (1.0 + s_max * s_max + t_max * t_max).sqrt(),
        face => {
            // `a / sqrt(1 + a^2 + t^2)` rises with `a`; at the largest `a`
            // it is largest at the smallest `|t|` when `a` is above 0 and
            // at the largest `|t|` otherwise.
            let a = if face == 2 { -s_lo } else { s_hi };
            let t = if a > 0.0 { t_min } else { t_max };
            a / (1.0 + a * a + t * t).sqrt()
        }
    };
    x_max < EDGE_X
}

/// The gas tile of `key`, or `None` where the density is 0 at every
/// vertex: [`density`] at each of [`HEIGHTS`] at every vertex direction,
/// and the fixed attenuation, albedo, forward, and temperature.
pub fn gas_tile(key: &SurfaceKey) -> Option<GasTile> {
    let dirs: Vec<[f64; 3]> = (0..TILE_VERTICES)
        .flat_map(|j| (0..TILE_VERTICES).map(move |i| (i, j)))
        .map(|(i, j)| vertex_direction(key, i as i64, j as i64))
        .collect();
    if dirs.iter().all(|&d| weight(d) == 0.0) {
        return None;
    }
    let mut density_block = Vec::with_capacity(HEIGHTS.len() * VERTEX_COUNT);
    for k in 0..HEIGHTS.len() {
        density_block.extend(dirs.iter().map(|&d| density(k, d)));
    }
    Some(GasTile {
        key: *key,
        attenuation: ATTENUATION,
        albedo: ALBEDO,
        forward: FORWARD,
        temperature: TEMPERATURE,
        heights: HEIGHTS.to_vec(),
        density: density_block,
    })
}

impl Module for UnevenGasModule {
    fn sources(_req: &Request) -> Vec<u64> {
        Vec::new()
    }

    fn compile(req: &Request, _tiles: &Tiles) -> Result<Vec<u8>, String> {
        match &req.key {
            ChunkKey::Registry => Ok(registry::encode(&Registry::empty())),
            ChunkKey::Frame(id) => Ok(frame_record::encode(&FrameRecord::empty(*id))),
            ChunkKey::Cell(cell) => {
                let g = cell.geometry(Meters::new(ROOT_EXTENT));
                let s = Section::empty(*cell, g.origin, g.edge).map_err(|e| e.to_string())?;
                Ok(matter::encode(&s, Compression::None))
            }
            ChunkKey::Surface(tile) if ends(tile) => Ok(gas::encode_empty_ends(tile)),
            ChunkKey::Surface(tile) => Ok(match gas_tile(tile) {
                Some(t) => gas::encode(&t, Compression::Zstd),
                None => gas::encode_empty(tile),
            }),
        }
    }
}

gx_module!(UnevenGasModule);

#[cfg(test)]
mod tests {
    use super::*;
    use gx_core::gas::Gas;
    use gx_core::module_io::{encode_request, encode_tiles};
    use gx_core::validate::LayerKind;
    use gx_core::validate_for_kind;
    use gx_module_guest::run_compile;

    fn compile_key(key: &str) -> Vec<u8> {
        let req = Request {
            origin_utc_ms: 0,
            span_seconds: 0,
            span_index: 0,
            key: key.parse().unwrap(),
        };
        run_compile::<UnevenGasModule>(&encode_request(&req), &encode_tiles(&[]).unwrap()).unwrap()
    }

    fn compile(key: &SurfaceKey) -> Vec<u8> {
        compile_key(&ChunkKey::Surface(*key).to_string())
    }

    /// Every key of levels 0 to `deepest` of frame 7.
    fn keys(deepest: u8) -> Vec<SurfaceKey> {
        let mut out = Vec::new();
        for face in 0..6u8 {
            for level in 0..=deepest {
                for x in 0..1u32 << level {
                    for y in 0..1u32 << level {
                        out.push(SurfaceKey::new(7, face, level, x, y).unwrap());
                    }
                }
            }
        }
        out
    }

    #[test]
    fn every_answer_passes_the_sheet_layer_check() {
        for key in ["registry", "frame-7", "7-1-0-1-0", "s-3-0-1-0-0"] {
            assert_eq!(
                validate_for_kind(key, &compile_key(key), LayerKind::Sheet),
                Ok(()),
                "{key}"
            );
        }
        for k in keys(DEEPEST + 1) {
            let key = ChunkKey::Surface(k).to_string();
            assert_eq!(
                validate_for_kind(&key, &compile(&k), LayerKind::Sheet),
                Ok(()),
                "{key}"
            );
        }
    }

    #[test]
    fn ends_exactly_where_stated() {
        let mut ends_count = 0;
        let mut empty_count = 0;
        let mut tiles = 0;
        for k in keys(DEEPEST) {
            let b = compile(&k);
            match gas::decode(&k, &b).unwrap() {
                Gas::Empty { ends: true, .. } => {
                    ends_count += 1;
                    assert!(ends(&k), "{k:?}");
                    // Nothing below it down to one level past the deepest.
                    for c in keys(DEEPEST + 1).iter().filter(|c| c.is_below(&k)) {
                        assert!(gas_tile(c).is_none(), "{c:?}");
                        assert!(gas::ends(&compile(c)), "{c:?}");
                    }
                }
                Gas::Empty { ends: false, .. } => {
                    empty_count += 1;
                    assert!(!ends(&k) && gas_tile(&k).is_none(), "{k:?}");
                }
                Gas::Tile(t) => {
                    tiles += 1;
                    assert!(!ends(&k));
                    assert_eq!(Some(*t), gas_tile(&k));
                }
            }
        }
        // Face 1 at level 0 lies wholly where the weight is 0.
        assert!(gas::ends(&compile(
            &SurfaceKey::new(7, 1, 0, 0, 0).unwrap()
        )));
        assert!(
            ends_count > 1 && tiles > 1,
            "{ends_count} {empty_count} {tiles}"
        );
        // Every key deeper than the deepest level is empty with ENDS.
        for (face, level, x, y) in [(0, 3, 4, 4), (4, 3, 0, 7), (2, 5, 9, 31), (0, 9, 300, 200)] {
            let k = SurfaceKey::new(7, face, level, x, y).unwrap();
            let b = compile(&k);
            assert_eq!(gas::decode(&k, &b), Ok(Gas::Empty { key: k, ends: true }));
        }
    }

    #[test]
    fn a_tile_and_its_children_agree_at_shared_vertices() {
        let mut compared = 0;
        for k in keys(DEEPEST - 1) {
            let parent = gas_tile(&k);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let c =
                    SurfaceKey::new(7, k.face, k.level + 1, 2 * k.x + dx, 2 * k.y + dy).unwrap();
                let child = gas_tile(&c);
                for j in (0..TILE_VERTICES).step_by(2) {
                    for i in (0..TILE_VERTICES).step_by(2) {
                        let (pi, pj) = (32 * dx as usize + i / 2, 32 * dy as usize + j / 2);
                        for h in 0..HEIGHTS.len() {
                            let at = |t: &Option<GasTile>, i, j| {
                                t.as_ref().map_or(0.0, |t| t.density(h, i, j))
                            };
                            assert_eq!(at(&parent, pi, pj), at(&child, i, j), "{c:?} {i} {j}");
                            compared += 1;
                        }
                    }
                }
            }
        }
        assert!(compared > 0);
    }

    #[test]
    fn denser_on_one_side_with_an_edge() {
        assert_eq!(weight([1.0, 0.0, 0.0]), 1.0);
        assert_eq!(weight([EDGE_X, 0.0, 0.0]), 0.0);
        assert_eq!(weight([-1.0, 0.0, 0.0]), 0.0);
        assert!(weight([0.0, 1.0, 0.0]) > 0.0);
        let Some(t) = gas_tile(&SurfaceKey::new(7, 4, 0, 0, 0).unwrap()) else {
            panic!("face 4 holds gas");
        };
        // Zero toward -x, gas toward +x, and nothing at the last height.
        assert_eq!(t.density(1, 0, 32), 0.0);
        assert!(t.density(1, 64, 32) > 0.0);
        assert!((0..VERTEX_COUNT).all(|v| t.density[8 * VERTEX_COUNT + v] == 0.0));
        // The straight line between the last two heights.
        let h = 0.5 * f64::from(HEIGHTS[7] + HEIGHTS[8]);
        let got = gas::density_at(&t, 64.0, 32.0, h);
        let want = 0.5 * f64::from(t.density(7, 64, 32));
        assert!((got / want - 1.0).abs() < 1e-12, "{got} {want}");
    }
}
