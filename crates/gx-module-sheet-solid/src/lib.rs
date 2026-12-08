//! A tiny example module for a sheet layer: a solid sheet in two caps, for
//! tests.
//!
//! Implements `client-compute.md` section 4 (module ABI v1) for a layer
//! with `sheet` true (`client-compute.md` section 2.2), whose output is
//! sheet tiles (`matter-format.md` section 13). Every value is made up:
//! the module is a fixture of the runtime and stands for no matter.
//!
//! - For a surface key of any frame (a layer's config decides which frames
//!   it is attached to) it returns a solid sheet tile ([`sheet_tile`]) with
//!   a level top at [`TOP`] meters, no rhythms, and a presence that is a
//!   fixed function of the vertex direction ([`presence`]): full in two
//!   caps about the frame's z axis, falling to none at their edges. A tile
//!   with no presence at any vertex or parent vertex is the empty sheet
//!   tile, flagged ENDS (`matter-format.md` section 13.5) where the key's
//!   whole square, with a margin of one quad of the key's level, lies
//!   outside the caps ([`ends`]): then every tile below it is empty too.
//! - For a cell key it returns the empty section of the cell under a root
//!   extent of [`ROOT_EXTENT`], for `registry` the empty registry, and for a
//!   frame key the empty frame record. It declares no frames.
//!
//! It reads no sources. Build it for `wasm32-unknown-unknown` to get the
//! module.

use gx_core::frame_record::{self, FrameRecord};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::{self, Compression, Section};
use gx_core::registry::{self, Registry};
use gx_core::sheet::{
    self, SheetTile, State, PARENT_TOP_COUNT, PARENT_VERTICES, TILE_VERTICES, TOP_COUNT,
    VERTEX_COUNT,
};
use gx_core::surface::{face_coord, vertex_direction, TILE_QUADS};
use gx_core::units::Meters;
use gx_module_guest::{gx_module, Module, Request, Tiles};

/// The example solid sheet module.
pub struct SolidSheetModule;

/// Edge of the root cube the empty sections are placed under, meters.
pub const ROOT_EXTENT: f64 = 2.0e7;

/// Density of the sheet's matter, kilograms per cubic meter.
pub const DENSITY: f32 = 600.0;

/// Refractive index of the sheet's matter.
pub const REFRACTIVE_INDEX: f32 = 1.25;

/// The top at every vertex, meters above the reference ellipsoid.
pub const TOP: f32 = 40.0;

/// Albedo bytes, long to short wavelength.
pub const ALBEDO: [u8; 3] = [204, 209, 217];

/// Clarity codes, long to short wavelength.
pub const CLARITY: [u8; 3] = [255, 255, 255];

/// Roughness byte.
pub const ROUGHNESS: u8 = 153;

/// Radiating temperature of the top, kelvin.
pub const TEMPERATURE: f32 = 250.0;

/// Full presence where the direction's `|z|` is at least this.
pub const CAP_INNER: f64 = 0.92;

/// Where the presence reaches 0, in the direction's `|z|`.
pub const CAP_OUTER: f64 = 0.90;

/// The presence byte at the unit direction `d` (frame axes): 255 where
/// `|d.z|` is at least [`CAP_INNER`], falling linearly to 0 at
/// [`CAP_OUTER`], rounded to the nearest byte. Only `-`, `*`, and `/` on
/// the direction, so every machine computes the same bytes.
pub fn presence(d: [f64; 3]) -> u8 {
    let v = ((d[2].abs() - CAP_OUTER) / (CAP_INNER - CAP_OUTER)).clamp(0.0, 1.0);
    (v * 255.0 + 0.5) as u8
}

/// True when the module answers `key` with an empty tile flagged ENDS: the
/// largest `|z|` of any direction through the key's square, widened by one
/// quad of the key's level on every side (vertices `-1` to `65`), is below
/// [`CAP_OUTER`], so [`presence`] is 0 at every vertex of this tile and of
/// every tile below it. On faces 0 to 3 the face's second axis is frame z
/// and `|z| = |t| / sqrt(1 + s^2 + t^2)`, largest at the smallest `|s|` and
/// the largest `|t|`; on faces 4 and 5 `|z| = 1 / sqrt(1 + s^2 + t^2)`,
/// largest at the smallest `|s|` and `|t|`. Only `+`, `*`, `/`, and `sqrt`.
pub fn ends(key: &SurfaceKey) -> bool {
    let range = |t: u32| {
        let lo = face_coord(key.level, t, -1);
        let hi = face_coord(key.level, t, TILE_QUADS as i64 + 1);
        let min = if lo <= 0.0 && hi >= 0.0 {
            0.0
        } else {
            lo.abs().min(hi.abs())
        };
        (min, lo.abs().max(hi.abs()))
    };
    let (s_min, _) = range(key.x);
    let (t_min, t_max) = range(key.y);
    let z_max = if key.face < 4 {
        t_max / (1.0 + s_min * s_min + t_max * t_max).sqrt()
    } else {
        1.0 / (1.0 + s_min * s_min + t_min * t_min).sqrt()
    };
    z_max < CAP_OUTER
}

/// The sheet tile of `key`, or `None` where the presence is 0 at every
/// vertex and every parent vertex: [`presence`] at every vertex, and at
/// the even vertices for the parent's (a parent's vertex is the same
/// direction as the child's vertex on it), and the fixed material.
pub fn sheet_tile(key: &SurfaceKey) -> Option<SheetTile> {
    let presence_at = |i: usize, j: usize| presence(vertex_direction(key, i as i64, j as i64));
    let own: Vec<u8> = (0..TILE_VERTICES)
        .flat_map(|j| (0..TILE_VERTICES).map(move |i| (i, j)))
        .map(|(i, j)| presence_at(i, j))
        .collect();
    let parent: Vec<u8> = (0..PARENT_VERTICES)
        .flat_map(|m| (0..PARENT_VERTICES).map(move |k| (k, m)))
        .map(|(k, m)| presence_at(2 * k, 2 * m))
        .collect();
    if own.iter().chain(&parent).all(|&p| p == 0) {
        return None;
    }
    Some(SheetTile {
        key: *key,
        state: State::Solid,
        density: DENSITY,
        refractive_index: REFRACTIVE_INDEX,
        rhythm_rates: Vec::new(),
        top: vec![TOP; TOP_COUNT],
        parent_top: vec![TOP; PARENT_TOP_COUNT],
        presence: own,
        parent_presence: parent,
        albedo: vec![ALBEDO.map(sheet::albedo_from_u8); VERTEX_COUNT],
        clarity: vec![CLARITY; VERTEX_COUNT],
        roughness: vec![ROUGHNESS; VERTEX_COUNT],
        temperature: vec![TEMPERATURE; VERTEX_COUNT],
        rhythm_terms: Vec::new(),
        parent_rhythm_terms: Vec::new(),
    })
}

impl Module for SolidSheetModule {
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
            ChunkKey::Surface(tile) if ends(tile) => Ok(sheet::encode_empty_ends(tile)),
            ChunkKey::Surface(tile) => Ok(match sheet_tile(tile) {
                Some(t) => sheet::encode(&t, Compression::Zstd),
                None => sheet::encode_empty(tile),
            }),
        }
    }
}

gx_module!(SolidSheetModule);

#[cfg(test)]
mod tests {
    use super::*;
    use gx_core::module_io::{encode_request, encode_tiles};
    use gx_core::sheet::Sheet;
    use gx_core::validate::LayerKind;
    use gx_core::validate_for_kind;
    use gx_module_guest::run_compile;

    fn compile(key: &str) -> Vec<u8> {
        let req = Request {
            origin_utc_ms: 0,
            span_seconds: 0,
            span_index: 0,
            key: key.parse().unwrap(),
        };
        run_compile::<SolidSheetModule>(&encode_request(&req), &encode_tiles(&[]).unwrap()).unwrap()
    }

    fn decode(key: &str) -> Sheet {
        let ChunkKey::Surface(k) = key.parse().unwrap() else {
            panic!("a surface key");
        };
        sheet::decode(&k, &compile(key)).unwrap()
    }

    #[test]
    fn every_answer_passes_the_sheet_layer_check() {
        for key in [
            "registry",
            "frame-7",
            "7-1-0-1-0",
            "s-7-0-0-0-0",
            "s-7-4-0-0-0",
            "s-7-5-2-1-2",
            "s-3-4-6-30-33",
        ] {
            assert_eq!(
                validate_for_kind(key, &compile(key), LayerKind::Sheet),
                Ok(()),
                "{key}"
            );
        }
    }

    #[test]
    fn nothing_below_an_ends_tile() {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        let mut count = 0;
        for face in 0..6u8 {
            for level in 0..=2u8 {
                for x in 0..1u32 << level {
                    for y in 0..1u32 << level {
                        let k = SurfaceKey::new(7, face, level, x, y).unwrap();
                        let b = compile(&ChunkKey::Surface(k).to_string());
                        if !sheet::ends(&b) {
                            continue;
                        }
                        count += 1;
                        assert_eq!(sheet::decode(&k, &b), Ok(Sheet::Empty(k)));
                        for l in level + 1..=4 {
                            let d = l - level;
                            for cx in x << d..(x + 1) << d {
                                for cy in y << d..(y + 1) << d {
                                    let c = SurfaceKey::new(7, face, l, cx, cy).unwrap();
                                    assert!(c.is_below(&k));
                                    if !seen.insert((face, l, cx, cy)) {
                                        continue;
                                    }
                                    let s = ChunkKey::Surface(c).to_string();
                                    assert!(matches!(decode(&s), Sheet::Empty(_)), "{s}");
                                    assert!(sheet_tile(&c).is_none(), "{s}");
                                }
                            }
                        }
                    }
                }
            }
        }
        // Faces 0 to 3 at level 0, and the corners of faces 4 and 5 at
        // level 2.
        assert!(count > 4, "{count}");
        assert!(!sheet::ends(&compile("s-7-4-0-0-0")));
        assert!(!sheet::ends(&compile("s-7-5-1-1-0")));
    }

    #[test]
    fn presence_ramp() {
        assert_eq!(presence([0.0, 0.0, 1.0]), 255);
        assert_eq!(presence([0.0, 0.0, -0.92]), 255);
        assert_eq!(presence([0.0, 0.0, 0.905]), 64);
        assert_eq!(presence([0.0, 0.0, -0.90]), 0);
        assert_eq!(presence([1.0, 0.0, 0.0]), 0);
    }

    #[test]
    fn two_caps_and_nothing_between() {
        // Face 0 never comes near the z axis.
        assert!(matches!(decode("s-7-0-0-0-0"), Sheet::Empty(_)));
        for key in ["s-7-4-0-0-0", "s-7-5-0-0-0"] {
            let Sheet::Tile(t) = decode(key) else {
                panic!("{key} holds a cap");
            };
            assert_eq!(t.state, State::Solid);
            assert!(t.rhythm_rates.is_empty());
            // The face center is on the z axis, the face corner far from it.
            assert_eq!(t.presence[32 + 65 * 32], 255);
            assert_eq!(t.presence[0], 0);
            assert!(t.presence.iter().any(|&p| p > 0 && p < 255));
            assert_eq!(t.parent_presence[16 + 33 * 16], 255);
        }
        let Sheet::Tile(deep) = decode("s-7-4-4-8-8") else {
            panic!("inside the cap");
        };
        assert!(deep.presence.iter().all(|&p| p == 255));
    }
}
