//! A tiny example module for an overlay layer that gives agitation only,
//! for tests.
//!
//! Implements `client-compute.md` section 4 (module ABI v1) for a layer
//! with `overlay` true (`client-compute.md` section 2.2), whose output is
//! overlay tiles version 2 with AGITATION and AGITATION_ONLY
//! (`matter-format.md` section 12). Every value is made up: the module is
//! a fixture of the runtime and stands for no matter.
//!
//! - For a surface key of any frame (a layer's config decides which frames
//!   and which sheet it is attached to) it returns an overlay tile
//!   ([`overlay_tile`]) whose coverage is a fixed function of the vertex
//!   direction ([`coverage`]): full in a band about the frame's xy plane,
//!   falling to none at its edges. Albedo and roughness are 0 and not
//!   composited; the agitation height and length codes are fixed, and the
//!   direction runs about the frame's z axis ([`direction`]). A tile with
//!   no coverage at any vertex or parent vertex is the empty overlay tile.
//! - For a cell key it returns the empty section of the cell under a root
//!   extent of [`ROOT_EXTENT`], for `registry` the empty registry, and for a
//!   frame key the empty frame record. It declares no frames.
//!
//! It reads no sources. Build it for `wasm32-unknown-unknown` to get the
//! module.

use gx_core::frame_record::{self, FrameRecord};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::{self, Compression, Section};
use gx_core::overlay::{
    self, AgitationChannels, OverlayTile, PARENT_COUNT, PARENT_VERTICES, TILE_VERTICES,
    VERTEX_COUNT,
};
use gx_core::registry::{self, Registry};
use gx_core::surface::vertex_direction;
use gx_core::units::Meters;
use gx_module_guest::{gx_module, Module, Request, Tiles};

/// The example agitation module.
pub struct AgitationModule;

/// Edge of the root cube the empty sections are placed under, meters.
pub const ROOT_EXTENT: f64 = 2.0e7;

/// Full coverage where the direction's `|z|` is at most this.
pub const BAND_INNER: f64 = 0.6;

/// Where the coverage reaches 0, in the direction's `|z|`.
pub const BAND_OUTER: f64 = 0.7;

/// The agitation height code at every vertex.
pub const HEIGHT: u8 = 185;

/// The agitation length code at every vertex.
pub const LENGTH: u8 = 139;

/// Length of the stored direction vector before rounding.
pub const DIRECTION_SCALE: f64 = 100.0;

/// The coverage byte at the unit direction `d` (frame axes): 255 where
/// `|d.z|` is at most [`BAND_INNER`], falling linearly to 0 at
/// [`BAND_OUTER`], rounded to the nearest byte. Only `-`, `*`, and `/` on
/// the direction, so every machine computes the same bytes.
pub fn coverage(d: [f64; 3]) -> u8 {
    let v = ((BAND_OUTER - d[2].abs()) / (BAND_OUTER - BAND_INNER)).clamp(0.0, 1.0);
    (v * 255.0 + 0.5) as u8
}

/// The nearest integer to `v`, halves away from zero, for `|v|` at most
/// [`DIRECTION_SCALE`].
fn nearest(v: f64) -> i8 {
    if v < 0.0 {
        -((0.5 - v) as i8)
    } else {
        (v + 0.5) as i8
    }
}

/// The agitation direction at the unit direction `d`: the `i8` vector
/// nearest `100 (-d.y, d.x, 0)`, which runs about the frame's z axis.
pub fn direction(d: [f64; 3]) -> [i8; 3] {
    [
        nearest(-DIRECTION_SCALE * d[1]),
        nearest(DIRECTION_SCALE * d[0]),
        0,
    ]
}

/// The overlay tile of `key`, or `None` where the coverage is 0 at every
/// vertex and every parent vertex: [`coverage`] and [`direction`] at every
/// vertex, [`coverage`] at the even vertices for the parent's (a parent's
/// vertex is the same direction as the child's vertex on it), albedo and
/// roughness 0, and the fixed agitation codes, AGITATION_ONLY.
pub fn overlay_tile(key: &SurfaceKey) -> Option<OverlayTile> {
    let at = |i: usize, j: usize| vertex_direction(key, i as i64, j as i64);
    let own: Vec<[f64; 3]> = (0..TILE_VERTICES)
        .flat_map(|j| (0..TILE_VERTICES).map(move |i| (i, j)))
        .map(|(i, j)| at(i, j))
        .collect();
    let parent_coverage: Vec<u8> = (0..PARENT_VERTICES)
        .flat_map(|m| (0..PARENT_VERTICES).map(move |k| (k, m)))
        .map(|(k, m)| coverage(at(2 * k, 2 * m)))
        .collect();
    let own_coverage: Vec<u8> = own.iter().map(|&d| coverage(d)).collect();
    if own_coverage.iter().chain(&parent_coverage).all(|&c| c == 0) {
        return None;
    }
    Some(OverlayTile {
        key: *key,
        coverage: own_coverage,
        albedo: vec![[0; 3]; VERTEX_COUNT],
        roughness: vec![0; VERTEX_COUNT],
        parent_coverage,
        parent_albedo: vec![[0; 3]; PARENT_COUNT],
        parent_roughness: vec![0; PARENT_COUNT],
        agitation: Some(Box::new(AgitationChannels {
            only: true,
            height: vec![HEIGHT; VERTEX_COUNT],
            length: vec![LENGTH; VERTEX_COUNT],
            direction: own.iter().map(|&d| direction(d)).collect(),
        })),
    })
}

impl Module for AgitationModule {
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
            ChunkKey::Surface(tile) => Ok(match overlay_tile(tile) {
                Some(t) => overlay::encode(&t, Compression::Zstd),
                None => overlay::encode_empty(tile),
            }),
        }
    }
}

gx_module!(AgitationModule);

#[cfg(test)]
mod tests {
    use super::*;
    use gx_core::module_io::{encode_request, encode_tiles};
    use gx_core::overlay::Overlay;
    use gx_core::validate_for_layer;
    use gx_module_guest::run_compile;

    fn compile(key: &str) -> Vec<u8> {
        let req = Request {
            origin_utc_ms: 0,
            span_seconds: 0,
            span_index: 0,
            key: key.parse().unwrap(),
        };
        run_compile::<AgitationModule>(&encode_request(&req), &encode_tiles(&[]).unwrap()).unwrap()
    }

    fn decode(key: &str) -> Overlay {
        let ChunkKey::Surface(k) = key.parse().unwrap() else {
            panic!("a surface key");
        };
        overlay::decode(&k, &compile(key)).unwrap()
    }

    #[test]
    fn every_answer_passes_the_overlay_layer_check() {
        for key in [
            "registry",
            "frame-7",
            "7-1-0-1-0",
            "s-7-0-0-0-0",
            "s-7-4-0-0-0",
            "s-7-4-4-8-8",
            "s-3-2-6-30-33",
        ] {
            assert_eq!(
                validate_for_layer(key, &compile(key), true),
                Ok(()),
                "{key}"
            );
        }
    }

    #[test]
    fn coverage_and_direction() {
        assert_eq!(coverage([1.0, 0.0, 0.0]), 255);
        assert_eq!(coverage([0.0, 0.8, -0.6]), 255);
        assert_eq!(coverage([0.0, 0.0, 0.675]), 64);
        assert_eq!(coverage([0.0, 0.0, -0.7]), 0);
        assert_eq!(direction([1.0, 0.0, 0.0]), [0, 100, 0]);
        assert_eq!(direction([0.6, 0.8, 0.0]), [-80, 60, 0]);
        assert_eq!(direction([0.0, -0.995, 0.1]), [100, 0, 0]);
        assert_eq!(direction([-0.123, 0.0, 0.99]), [0, -12, 0]);
    }

    #[test]
    fn a_band_of_agitation_only() {
        let Overlay::Tile(t) = decode("s-9-0-0-0-0") else {
            panic!("face 0 is in the band");
        };
        assert!(!t.composites_material());
        // The face center is the frame's x axis; the middle of the face's
        // edge toward the z axis is out of the band.
        assert_eq!(t.coverage[32 + 65 * 32], 255);
        assert_eq!(t.coverage[32], 0);
        let a = t.agitation.as_ref().unwrap();
        assert!(a.height.iter().all(|&h| h == HEIGHT));
        assert_eq!(a.direction[32 + 65 * 32], [0, 100, 0]);
        let Overlay::Tile(cap) = decode("s-9-4-0-0-0") else {
            panic!("the face corners are in the band");
        };
        assert_eq!(cap.coverage[32 + 65 * 32], 0);
        assert_eq!(cap.coverage[0], 255);
        assert!(cap.coverage.iter().any(|&c| c > 0 && c < 255));
        assert!(matches!(decode("s-9-4-4-8-8"), Overlay::Empty(_)));
    }
}
