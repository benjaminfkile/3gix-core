//! A tiny example module for a sheet layer: one gas, the same over the
//! whole frame, for tests.
//!
//! Implements `client-compute.md` section 4 (module ABI v1) for a layer
//! with `sheet` true (`client-compute.md` section 2.2) that answers surface
//! keys with gas tiles (`matter-format.md` section 14). Every value is made
//! up: the module is a fixture of the runtime and stands for no matter.
//!
//! - For a surface key of level 0 of any frame (a layer's config decides
//!   which frames it is attached to) it returns a gas tile ([`gas_tile`])
//!   with the [`HEIGHTS`] and the density [`density`] at every vertex: the
//!   same at every place, falling with height by one exponential up to
//!   [`BEND_HEIGHT`] and by a steeper one above it, so the exponential
//!   rule between heights (section 14.3) meets two rates. The attenuation
//!   rises from the long band to the short band by a factor of 5, the
//!   albedo is 1 in every band, and `forward` is 0.
//! - For a surface key of level 1 or deeper it returns the empty gas tile
//!   flagged ENDS (section 14.6): the level 0 tiles hold everything.
//! - For a cell key it returns the empty section of the cell under a root
//!   extent of [`ROOT_EXTENT`], for `registry` the empty registry, and for a
//!   frame key the empty frame record. It declares no frames.
//!
//! It reads no sources, so it knows no frame's radii: the heights are
//! fixed, from [`HEIGHTS`]`[0]` below the reference ellipsoid to a top of
//! 4 percent of a made-up radius [`RADIUS`]. Build it for
//! `wasm32-unknown-unknown` to get the module.

use gx_core::detmath;
use gx_core::frame_record::{self, FrameRecord};
use gx_core::gas::{self, GasTile, VERTEX_COUNT};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::{self, Compression, Section};
use gx_core::registry::{self, Registry};
use gx_core::units::Meters;
use gx_module_guest::{gx_module, Module, Request, Tiles};

/// The example gas module.
pub struct GasModule;

/// Edge of the root cube the empty sections are placed under, meters.
pub const ROOT_EXTENT: f64 = 2.0e7;

/// The made-up radius the top is chosen against, meters: [`HEIGHTS`] ends
/// at 4 percent of it.
pub const RADIUS: f64 = 2.5e6;

/// The heights, meters above the reference ellipsoid, strictly ascending:
/// from below the ellipsoid to the top at `0.04` [`RADIUS`].
pub const HEIGHTS: [f32; 12] = [
    -2.0e3, 0.0, 4.0e3, 8.0e3, 1.3e4, 1.9e4, 2.6e4, 3.4e4, 4.4e4, 5.8e4, 7.6e4, 1.0e5,
];

/// The density at height 0, kilograms per cubic meter.
pub const DENSITY_0: f64 = 1.6;

/// The distance over which the density falls by `e` below
/// [`BEND_HEIGHT`], meters.
pub const SCALE_LOW: f64 = 8.0e3;

/// The distance over which the density falls by `e` above
/// [`BEND_HEIGHT`], meters.
pub const SCALE_HIGH: f64 = 5.5e3;

/// The height where the fall steepens, meters (one of [`HEIGHTS`]).
pub const BEND_HEIGHT: f64 = 2.6e4;

/// Mass attenuation per band, long to short wavelength, square meters per
/// kilogram: the short band is 5 times the long one.
pub const ATTENUATION: [f32; 3] = [6.0e-6, 1.4e-5, 3.0e-5];

/// The share of the extinction that is scattering, per band.
pub const ALBEDO: [f32; 3] = [1.0, 1.0, 1.0];

/// The number `g` of the scattering law (section 14.4).
pub const FORWARD: f32 = 0.0;

/// The temperature the gas radiates at, kelvin.
pub const TEMPERATURE: f32 = 205.0;

/// The density at height `h` meters, kilograms per cubic meter:
/// [`DENSITY_0`] `exp(-h / SCALE_LOW)` up to [`BEND_HEIGHT`], and above it
/// the same value at the bend times `exp(-(h - BEND_HEIGHT) / SCALE_HIGH)`.
/// [`detmath::exp`] only, so every machine computes the same bits.
pub fn density(h: f64) -> f64 {
    if h <= BEND_HEIGHT {
        DENSITY_0 * detmath::exp(-h / SCALE_LOW)
    } else {
        DENSITY_0
            * detmath::exp(-BEND_HEIGHT / SCALE_LOW)
            * detmath::exp(-(h - BEND_HEIGHT) / SCALE_HIGH)
    }
}

/// The gas tile of `key`: [`density`] at each of [`HEIGHTS`] at every
/// vertex, and the fixed attenuation, albedo, forward, and temperature.
pub fn gas_tile(key: &SurfaceKey) -> GasTile {
    GasTile {
        key: *key,
        attenuation: ATTENUATION,
        albedo: ALBEDO,
        forward: FORWARD,
        temperature: TEMPERATURE,
        heights: HEIGHTS.to_vec(),
        density: HEIGHTS
            .iter()
            .flat_map(|&h| std::iter::repeat_n(density(f64::from(h)) as f32, VERTEX_COUNT))
            .collect(),
    }
}

impl Module for GasModule {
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
            ChunkKey::Surface(tile) if tile.level > 0 => Ok(gas::encode_empty_ends(tile)),
            ChunkKey::Surface(tile) => Ok(gas::encode(&gas_tile(tile), Compression::Zstd)),
        }
    }
}

gx_module!(GasModule);

#[cfg(test)]
mod tests {
    use super::*;
    use gx_core::gas::Gas;
    use gx_core::module_io::{encode_request, encode_tiles};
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
        run_compile::<GasModule>(&encode_request(&req), &encode_tiles(&[]).unwrap()).unwrap()
    }

    fn decode(key: &SurfaceKey) -> Gas {
        gas::decode(key, &compile(&ChunkKey::Surface(*key).to_string())).unwrap()
    }

    #[test]
    fn every_answer_passes_the_sheet_layer_check() {
        for key in [
            "registry",
            "frame-7",
            "7-1-0-1-0",
            "s-7-0-0-0-0",
            "s-7-5-0-0-0",
            "s-7-4-1-1-0",
            "s-3-2-6-30-33",
        ] {
            assert_eq!(
                validate_for_kind(key, &compile(key), LayerKind::Sheet),
                Ok(()),
                "{key}"
            );
        }
    }

    #[test]
    fn ends_exactly_below_level_0() {
        for frame in [3u64, 7] {
            for face in 0..6u8 {
                let root = SurfaceKey::new(frame, face, 0, 0, 0).unwrap();
                let Gas::Tile(t) = decode(&root) else {
                    panic!("level 0 holds the gas");
                };
                assert_eq!(*t, gas_tile(&root));
                for level in 1..=3u8 {
                    let n = 1u32 << level;
                    for (x, y) in [(0, 0), (n - 1, 0), (n / 2, n - 1)] {
                        let k = SurfaceKey::new(frame, face, level, x, y).unwrap();
                        let b = compile(&ChunkKey::Surface(k).to_string());
                        assert!(gas::ends(&b), "{k:?}");
                        assert_eq!(gas::decode(&k, &b), Ok(Gas::Empty { key: k, ends: true }));
                    }
                }
            }
        }
    }

    #[test]
    fn the_same_at_every_vertex_and_falling() {
        let t = gas_tile(&SurfaceKey::new(7, 4, 0, 0, 0).unwrap());
        for k in 0..HEIGHTS.len() {
            let d = t.density(k, 0, 0);
            assert!((0..VERTEX_COUNT).all(|v| t.density[k * VERTEX_COUNT + v] == d));
            if k > 0 {
                assert!(d < t.density(k - 1, 0, 0), "{k}");
            }
        }
        assert_eq!(t.density(1, 0, 0), DENSITY_0 as f32);
        assert!((ATTENUATION[2] / ATTENUATION[0] - 5.0).abs() < 1e-6);
        assert_eq!(f64::from(HEIGHTS[11]), 0.04 * RADIUS);
        assert!(HEIGHTS.contains(&(BEND_HEIGHT as f32)));
    }

    #[test]
    fn the_fall_bends_once() {
        // The rate of the exponential between two heights, per meter.
        let t = gas_tile(&SurfaceKey::new(7, 0, 0, 0, 0).unwrap());
        let rate = |k: usize| {
            let d = |k: usize| f64::from(t.density(k, 9, 40));
            let h = |k: usize| f64::from(HEIGHTS[k]);
            detmath::ln(d(k) / d(k + 1)) / (h(k + 1) - h(k))
        };
        for k in 0..HEIGHTS.len() - 1 {
            let want = if HEIGHTS[k + 1] as f64 <= BEND_HEIGHT {
                1.0 / SCALE_LOW
            } else {
                1.0 / SCALE_HIGH
            };
            assert!((rate(k) * want.recip() - 1.0).abs() < 1e-5, "{k}");
        }
        // Halfway between two heights the core library's rule gives the
        // exponential through the two stored values.
        let mid = 0.5 * f64::from(HEIGHTS[8] + HEIGHTS[9]);
        let want = (f64::from(t.density(8, 0, 0)) * f64::from(t.density(9, 0, 0))).sqrt();
        let got = gas::density_at(&t, 20.5, 3.25, mid);
        assert!((got / want - 1.0).abs() < 1e-12, "{got} {want}");
    }
}
