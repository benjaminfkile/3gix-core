//! The example sheet, agitation, and gas modules' vectors
//! (`client-compute.md` section 4), written under `module-sheet/`
//! (`crates/gx-module-sheet`), `module-sheet-solid/`
//! (`crates/gx-module-sheet-solid`), `module-agitation/`
//! (`crates/gx-module-agitation`), `module-gas/` (`crates/gx-module-gas`),
//! and `module-gas-uneven/` (`crates/gx-module-gas-uneven`).
//!
//! Each directory holds version 1 module vectors (`NAME.request.bin`,
//! `NAME.tiles.bin`, `NAME.sha256`, and `index.json` with each key and
//! hash) as `module-overlay/` does: the empty registry, frame record, and
//! section, a level-0 tile, a deep tile, a tile across a cap's or band's
//! edge where the module has one, an empty tile where the module has one
//! (for `module-sheet-solid/` flagged ENDS, with a key that gets ENDS and
//! a key below it),
//! and a tile of another frame. For the gas modules a vertex is full where
//! the density at the first height is above 0, and a tile is across an
//! edge where some vertices are full and some are not; `module-gas/` has
//! ENDS on every key below level 0, `module-gas-uneven/` where its gas
//! ends and below level 2. Every answer passes the layer check of its
//! layer kind, and the generator checks each case is what its name says.

use std::collections::BTreeMap;

use gx_core::gas::{self, Gas};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::module_io::{encode_request, encode_tiles, ModuleRequest};
use gx_core::overlay::{self, Overlay};
use gx_core::sha256::{sha256, to_hex};
use gx_core::sheet::{self, Sheet};
use gx_core::validate::LayerKind;
use gx_module_agitation::AgitationModule;
use gx_module_gas::GasModule;
use gx_module_gas_uneven::UnevenGasModule;
use gx_module_guest::{run_compile, Module};
use gx_module_sheet::SheetModule;
use gx_module_sheet_solid::SolidSheetModule;
use serde_json::json;

use crate::{pretty, File};

/// What a surface case must hold: values all full, some partial, or none.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Fill {
    /// Not a surface key.
    NotSurface,
    /// Presence or coverage 255 at every vertex.
    Full,
    /// Some vertex between 0 and 255: across an edge.
    Edge,
    /// The empty tile without ENDS.
    Empty,
    /// The empty tile flagged ENDS (`matter-format.md` sections 12.4 and
    /// 13.5).
    Ends,
}

/// The presence or coverage bytes of a surface answer, `None` when empty.
/// For a gas tile, 255 at a vertex with density above 0 at the first
/// height and 0 at one without.
fn fill_of(key: &SurfaceKey, bytes: &[u8], kind: LayerKind) -> Option<Vec<u8>> {
    if kind == LayerKind::Sheet && gas::is_gas(bytes) {
        return match gas::decode(key, bytes).expect("valid gas") {
            Gas::Empty { .. } => None,
            Gas::Tile(t) => Some(
                t.density[..gas::VERTEX_COUNT]
                    .iter()
                    .map(|&d| if d > 0.0 { 255 } else { 0 })
                    .collect(),
            ),
        };
    }
    match kind {
        LayerKind::Sheet => match sheet::decode(key, bytes).expect("valid sheet") {
            Sheet::Empty(_) => None,
            Sheet::Tile(t) => Some(t.presence),
        },
        _ => match overlay::decode(key, bytes).expect("valid overlay") {
            Overlay::Empty(_) => None,
            Overlay::Tile(t) => Some(t.coverage),
        },
    }
}

fn module_files<M: Module>(dir: &str, kind: LayerKind, cases: &[(&str, &str, Fill)]) -> Vec<File> {
    let mut out = Vec::new();
    let mut index = BTreeMap::new();
    for &(name, key, fill) in cases {
        let chunk = key.parse::<ChunkKey>().expect("fixed keys are valid");
        let req = ModuleRequest {
            origin_utc_ms: 0,
            span_seconds: 0,
            span_index: 0,
            key: chunk,
        };
        let request = encode_request(&req);
        let tiles = encode_tiles(&[]).expect("no tiles");
        let section = run_compile::<M>(&request, &tiles).expect("cases compile");
        assert_eq!(
            gx_core::validate_for_kind(key, &section, kind),
            Ok(()),
            "{dir} {key}"
        );
        let got = match chunk {
            ChunkKey::Surface(s) => match fill_of(&s, &section, kind) {
                None if sheet::ends(&section) || overlay::ends(&section) || gas::ends(&section) => {
                    Fill::Ends
                }
                None => Fill::Empty,
                Some(v) if v.iter().all(|&b| b == 255) => Fill::Full,
                Some(v) if v.iter().any(|&b| b > 0 && b < 255) => Fill::Edge,
                Some(v) if gas::is_gas(&section) && v.contains(&0) && v.contains(&255) => {
                    Fill::Edge
                }
                Some(_) => panic!("{dir} {key}: neither full nor across an edge"),
            },
            _ => Fill::NotSurface,
        };
        assert_eq!(got, fill, "{dir} {key}");
        let hash = to_hex(&sha256(&section));
        index.insert(name, json!({ "key": key, "sha256": hash }));
        out.push((format!("{dir}/{name}.request.bin"), request));
        out.push((format!("{dir}/{name}.tiles.bin"), tiles));
        out.push((
            format!("{dir}/{name}.sha256"),
            format!("{hash}\n").into_bytes(),
        ));
    }
    out.push((
        format!("{dir}/index.json"),
        pretty(&json!({ "cases": index })),
    ));
    out
}

/// The cases every module answers with an empty record.
const EMPTY_ANSWERS: [(&str, &str, Fill); 3] = [
    ("01-registry", "registry", Fill::NotSurface),
    ("02-frame", "frame-7", Fill::NotSurface),
    ("03-cell", "7-1-0-1-0", Fill::NotSurface),
];

/// Every example sheet, agitation, and gas module vector file.
pub fn files() -> Vec<File> {
    let with = |rest: &[(&'static str, &'static str, Fill)]| {
        let mut v = EMPTY_ANSWERS.to_vec();
        v.extend_from_slice(rest);
        v
    };
    let mut out = module_files::<SheetModule>(
        "module-sheet",
        LayerKind::Sheet,
        &with(&[
            ("04-level-0", "s-7-0-0-0-0", Fill::Full),
            ("05-deep", "s-7-4-9-300-211", Fill::Full),
            ("06-other-frame", "s-3-5-2-1-2", Fill::Full),
        ]),
    );
    out.extend(module_files::<SolidSheetModule>(
        "module-sheet-solid",
        LayerKind::Sheet,
        &with(&[
            ("04-level-0", "s-7-4-0-0-0", Fill::Edge),
            ("05-deep", "s-7-4-6-32-32", Fill::Full),
            ("06-cap-edge", "s-7-4-2-2-1", Fill::Edge),
            ("07-empty", "s-7-0-0-0-0", Fill::Ends),
            ("08-other-frame", "s-3-5-2-1-2", Fill::Edge),
            ("09-ends", "s-7-4-2-0-3", Fill::Ends),
            ("10-below-ends", "s-7-4-4-1-14", Fill::Ends),
        ]),
    ));
    out.extend(module_files::<AgitationModule>(
        "module-agitation",
        LayerKind::Overlay,
        &with(&[
            ("04-level-0", "s-7-0-0-0-0", Fill::Edge),
            ("05-deep", "s-7-0-8-100-200", Fill::Full),
            ("06-band-edge", "s-7-0-3-4-7", Fill::Edge),
            ("07-empty", "s-7-4-4-8-8", Fill::Empty),
            ("08-other-frame", "s-3-2-2-1-2", Fill::Full),
        ]),
    ));
    out.extend(module_files::<GasModule>(
        "module-gas",
        LayerKind::Sheet,
        &with(&[
            ("04-level-0", "s-7-0-0-0-0", Fill::Full),
            ("05-level-0-face-4", "s-7-4-0-0-0", Fill::Full),
            ("06-level-1", "s-7-0-1-1-0", Fill::Ends),
            ("07-deep", "s-7-4-6-32-32", Fill::Ends),
            ("08-other-frame", "s-3-5-0-0-0", Fill::Full),
        ]),
    ));
    out.extend(module_files::<UnevenGasModule>(
        "module-gas-uneven",
        LayerKind::Sheet,
        &with(&[
            ("04-level-0", "s-7-0-0-0-0", Fill::Full),
            ("05-level-0-edge", "s-7-4-0-0-0", Fill::Edge),
            ("06-level-2", "s-7-2-2-1-2", Fill::Full),
            ("07-level-2-edge", "s-7-2-2-2-1", Fill::Edge),
            ("08-ends", "s-7-1-0-0-0", Fill::Ends),
            ("09-ends-level-2", "s-7-2-2-3-1", Fill::Ends),
            ("10-level-3", "s-7-0-3-4-4", Fill::Ends),
            ("11-other-frame", "s-3-0-1-0-0", Fill::Full),
        ]),
    ));
    out
}
