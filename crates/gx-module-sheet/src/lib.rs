//! A tiny example module for a sheet layer: a fluid sheet, for tests.
//!
//! Implements `client-compute.md` section 4 (module ABI v1) for a layer
//! with `sheet` true (`client-compute.md` section 2.2), whose output is
//! sheet tiles (`matter-format.md` section 13). Every value is made up:
//! the module is a fixture of the runtime and stands for no matter.
//!
//! - For a surface key of any frame (a layer's config decides which frames
//!   it is attached to) it returns a fluid sheet tile ([`sheet_tile`]): a
//!   level top at [`TOP`] meters at every vertex, present everywhere, one
//!   material, and two rhythms ([`RHYTHM_RATES`]) whose coefficients are a
//!   fixed function of the vertex direction ([`rhythm_coefficients`]).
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
    self, RhythmTerms, SheetTile, State, PARENT_COUNT, PARENT_RHYTHM_SIDE, PARENT_RHYTHM_STEP,
    PARENT_TOP_COUNT, RHYTHM_SIDE, RHYTHM_STEP, TOP_COUNT, VERTEX_COUNT,
};
use gx_core::surface::vertex_direction;
use gx_core::units::Meters;
use gx_module_guest::{gx_module, Module, Request, Tiles};

/// The example fluid sheet module.
pub struct SheetModule;

/// Edge of the root cube the empty sections are placed under, meters.
pub const ROOT_EXTENT: f64 = 2.0e7;

/// Density of the sheet's matter, kilograms per cubic meter.
pub const DENSITY: f32 = 800.0;

/// Refractive index of the sheet's matter.
pub const REFRACTIVE_INDEX: f32 = 1.25;

/// The top at every vertex, meters above the reference ellipsoid.
pub const TOP: f32 = 0.0;

/// Albedo bytes, long to short wavelength.
pub const ALBEDO: [u8; 3] = [5, 20, 51];

/// Clarity codes, long to short wavelength.
pub const CLARITY: [u8; 3] = [145, 123, 106];

/// Roughness byte.
pub const ROUGHNESS: u8 = 26;

/// Radiating temperature of the top, kelvin.
pub const TEMPERATURE: f32 = 280.0;

/// The rhythm rates in header order (strictly ascending, section 13.2),
/// radians per second: the slow rhythm, then the fast one.
pub const RHYTHM_RATES: [f64; 2] = [9.0e-5, 2.0e-4];

/// The cosine and sine coefficients, meters, of each rhythm in header
/// order at the unit direction `d` (frame axes): the slow rhythm
/// (`9.0e-5` rad/s) has `(0.5 d.z, 0)`, the fast one (`2.0e-4` rad/s)
/// `(1.5 d.x, 1.5 d.y)`. Only `*` on the direction, so every machine
/// computes the same bytes.
pub fn rhythm_coefficients(d: [f64; 3]) -> [[f64; 2]; 2] {
    [[0.5 * d[2], 0.0], [1.5 * d[0], 1.5 * d[1]]]
}

/// The terms of every rhythm at `side` squared stored vertices `(step p,
/// step q)` of `key`, row major with `q` outer.
fn terms(key: &SurfaceKey, side: usize, step: usize) -> Vec<RhythmTerms> {
    let at: Vec<[[f64; 2]; 2]> = (0..side)
        .flat_map(|q| (0..side).map(move |p| (p, q)))
        .map(|(p, q)| {
            rhythm_coefficients(vertex_direction(key, (step * p) as i64, (step * q) as i64))
        })
        .collect();
    (0..RHYTHM_RATES.len())
        .map(|r| RhythmTerms {
            cos: at.iter().map(|c| c[r][0] as f32).collect(),
            sin: at.iter().map(|c| c[r][1] as f32).collect(),
        })
        .collect()
}

/// The sheet tile of `key`: the fixed material everywhere and the rhythm
/// terms of [`rhythm_coefficients`] at the stored vertices, and at the
/// parent's stored vertices `(16p, 16q)` for the parent terms (a parent's
/// vertex is the same direction as the child's vertex on it).
pub fn sheet_tile(key: &SurfaceKey) -> SheetTile {
    SheetTile {
        key: *key,
        state: State::Fluid,
        density: DENSITY,
        refractive_index: REFRACTIVE_INDEX,
        rhythm_rates: RHYTHM_RATES.to_vec(),
        top: vec![TOP; TOP_COUNT],
        parent_top: vec![TOP; PARENT_TOP_COUNT],
        presence: vec![255; VERTEX_COUNT],
        parent_presence: vec![255; PARENT_COUNT],
        albedo: vec![ALBEDO.map(sheet::albedo_from_u8); VERTEX_COUNT],
        clarity: vec![CLARITY; VERTEX_COUNT],
        roughness: vec![ROUGHNESS; VERTEX_COUNT],
        temperature: vec![TEMPERATURE; VERTEX_COUNT],
        rhythm_terms: terms(key, RHYTHM_SIDE, RHYTHM_STEP),
        parent_rhythm_terms: terms(key, PARENT_RHYTHM_SIDE, PARENT_RHYTHM_STEP),
    }
}

impl Module for SheetModule {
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
            ChunkKey::Surface(tile) => Ok(sheet::encode(&sheet_tile(tile), Compression::Zstd)),
        }
    }
}

gx_module!(SheetModule);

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
        run_compile::<SheetModule>(&encode_request(&req), &encode_tiles(&[]).unwrap()).unwrap()
    }

    fn decode(key: &str) -> SheetTile {
        let ChunkKey::Surface(k) = key.parse().unwrap() else {
            panic!("a surface key");
        };
        let Sheet::Tile(t) = sheet::decode(&k, &compile(key)).unwrap() else {
            panic!("every surface key has a sheet");
        };
        *t
    }

    #[test]
    fn every_answer_passes_the_sheet_layer_check() {
        for key in [
            "registry",
            "frame-7",
            "7-1-0-1-0",
            "s-7-0-0-0-0",
            "s-7-4-1-1-0",
            "s-3-5-6-17-40",
        ] {
            assert_eq!(
                validate_for_kind(key, &compile(key), LayerKind::Sheet),
                Ok(()),
                "{key}"
            );
        }
    }

    #[test]
    fn a_level_top_with_rhythms_of_the_direction() {
        let t = decode("s-9-0-0-0-0");
        assert_eq!(t.state, State::Fluid);
        assert!(t.top.iter().chain(&t.parent_top).all(|&h| h == 0.0));
        assert!(t.presence.iter().all(|&p| p == 255));
        // The face center of face 0 is the frame's x axis: the fast
        // rhythm's cosine coefficient is 1.5 there, the rest 0.
        let c = 4 + RHYTHM_SIDE * 4;
        assert_eq!(t.rhythm_terms[1].cos[c], 1.5);
        assert_eq!(t.rhythm_terms[1].sin[c], 0.0);
        assert_eq!(t.rhythm_terms[0].cos[c], 0.0);
        assert!(t.rhythm_terms[0].sin.iter().all(|&b| b == 0.0));
        // At level 0 the parent's terms are the tile's own.
        for q in 0..PARENT_RHYTHM_SIDE {
            for p in 0..PARENT_RHYTHM_SIDE {
                for r in 0..2 {
                    assert_eq!(
                        t.parent_rhythm_terms[r].cos[p + PARENT_RHYTHM_SIDE * q],
                        t.rhythm_terms[r].cos[2 * p + RHYTHM_SIDE * 2 * q]
                    );
                }
            }
        }
    }

    #[test]
    fn every_frame_gets_the_same_sheet() {
        let a = decode("s-7-4-2-1-3");
        let b = decode("s-12-4-2-1-3");
        assert_eq!(a.rhythm_terms, b.rhythm_terms);
        assert_eq!(a.albedo, b.albedo);
    }
}
