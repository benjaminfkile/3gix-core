//! Sheet tile conformance vectors, written under `sheet/`
//! (`matter-format.md` section 13, `client-compute.md` section 2.2).
//!
//! - `valid/NAME.bin` is a valid sheet tile: no rhythms, 2 rhythms, and 16
//!   rhythms, each compressed and not, version 3 tiles (16 bit albedo,
//!   values that are not multiples of 257) compressed and not, the empty
//!   tile, and the empty tiles flagged ENDS of versions 2 and 3.
//!   `valid/index.json` maps each file to the key it validates under and
//!   its rhythm count.
//! - `invalid/CODE-RULE.bin` breaks exactly one rule of section 13.6
//!   (codes 1061 to 1075 and 1079) and is checked under a sheet layer
//!   (`gx_validate_kind` with `kind` 2). `invalid/index.json` gives the key
//!   every file is validated under and maps each file name to its code.
//! - `layer/NAME.bin` with `layer/index.json` are layer kind cases
//!   (`gx_validate_kind`): each names its key, the layer kind (0 plain, 1
//!   overlay, 2 sheet), and the expected code (0 for accepted, 1076 and
//!   1077 for refused).
//!
//! Every value is made up.

use std::collections::BTreeMap;

use gx_core::error::codes;
use gx_core::frame_record::{self, FrameRecord};
use gx_core::key::{CellKey, ChunkKey, SurfaceKey};
use gx_core::matter::{self, Compression, Section};
use gx_core::overlay;
use gx_core::registry::{self, Registry};
use gx_core::sheet::{
    self, albedo_from_u8, RhythmTerms, SheetTile, State, BLOCK_FIXED_LEN, HEADER_LEN, PARENT_COUNT,
    PARENT_RHYTHM_COUNT, PARENT_TOP_COUNT, RATE_LEN, RHYTHM_COUNT, TOP_COUNT, VERTEX_COUNT,
};
use gx_core::surface;
use gx_core::units::Meters;
use gx_core::validate::LayerKind;
use serde_json::json;

use crate::{pretty, File};

/// The key every invalid vector is validated under.
const KEY: &str = "s-7-2-3-5-6";

fn key() -> SurfaceKey {
    SurfaceKey::new(7, 2, 3, 5, 6).expect("fixed key")
}

fn tile(rhythms: usize) -> SheetTile {
    SheetTile {
        key: key(),
        state: if rhythms == 0 {
            State::Solid
        } else {
            State::Fluid
        },
        density: 1500.0 - 25.0 * rhythms as f32,
        refractive_index: 1.0 + 0.0625 * rhythms as f32,
        rhythm_rates: (0..rhythms).map(|k| 0.0005 * (k + 1) as f64).collect(),
        top: (0..TOP_COUNT)
            .map(|i| (i % 89) as f32 * 0.5 - 4.0)
            .collect(),
        parent_top: (0..PARENT_TOP_COUNT)
            .map(|i| (i % 37) as f32 * 0.25)
            .collect(),
        presence: (0..VERTEX_COUNT).map(|i| (i * 5 % 256) as u8).collect(),
        parent_presence: (0..PARENT_COUNT).map(|i| (i * 11 % 256) as u8).collect(),
        albedo: (0..VERTEX_COUNT)
            .map(|i| [(i % 233) as u8, (i % 229) as u8, (i % 227) as u8].map(albedo_from_u8))
            .collect(),
        clarity: (0..VERTEX_COUNT)
            .map(|i| [(i % 191) as u8, (i % 181) as u8, (i % 173) as u8])
            .collect(),
        roughness: (0..VERTEX_COUNT).map(|i| (i % 61) as u8).collect(),
        temperature: (0..VERTEX_COUNT).map(|i| 180.0 + (i % 50) as f32).collect(),
        rhythm_terms: (0..rhythms)
            .map(|k| RhythmTerms {
                cos: (0..RHYTHM_COUNT).map(|i| (i % 13) as f32 * 0.125).collect(),
                sin: vec![-(k as f32) * 0.5; RHYTHM_COUNT],
            })
            .collect(),
        parent_rhythm_terms: (0..rhythms)
            .map(|k| RhythmTerms {
                cos: vec![0.75; PARENT_RHYTHM_COUNT],
                sin: vec![k as f32 * 0.25; PARENT_RHYTHM_COUNT],
            })
            .collect(),
    }
}

/// [`tile`] with 16 bit albedo values that are not multiples of 257.
pub fn tile_v3(rhythms: usize) -> SheetTile {
    let mut t = tile(rhythms);
    t.albedo = (0..VERTEX_COUNT)
        .map(|i| {
            let v = [
                (i * 37 + 3) % 65536,
                (i * 101 + 5) % 65536,
                (i * 7 + 1000) % 65536,
            ];
            v.map(|x| {
                let x = x as u16;
                if x.is_multiple_of(257) {
                    x ^ 1
                } else {
                    x
                }
            })
        })
        .collect();
    t
}

fn valid() -> Vec<File> {
    let mut files: Vec<(String, usize, Vec<u8>)> = Vec::new();
    for n in [0usize, 2, 16] {
        files.push((
            format!("rhythms-{n}-raw"),
            n,
            sheet::encode(&tile(n), Compression::None),
        ));
        files.push((
            format!("rhythms-{n}-zstd"),
            n,
            sheet::encode(&tile(n), Compression::Zstd),
        ));
    }
    files.push(("empty".into(), 0, sheet::encode_empty(&key())));
    files.push(("ends".into(), 0, sheet::encode_empty_ends(&key())));
    let mut ends_v3 = sheet::encode_empty_ends(&key());
    ends_v3[4] = 3;
    files.push(("ends-v3".into(), 0, ends_v3));
    for (name, c) in [
        ("v3-raw", Compression::None),
        ("v3-zstd", Compression::Zstd),
    ] {
        files.push((name.into(), 2, sheet::encode_v3(&tile_v3(2), c)));
    }
    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, n, bytes) in files {
        let file = format!("{name}.bin");
        index.insert(file.clone(), json!({ "key": KEY, "rhythms": n }));
        out.push((format!("sheet/valid/{file}"), bytes));
    }
    out.push((
        "sheet/valid/index.json".into(),
        pretty(&json!({ "tiles": index })),
    ));
    out
}

fn invalid() -> Vec<File> {
    let raw = sheet::encode(&tile(2), Compression::None);
    let zstd = sheet::encode(&tile(2), Compression::Zstd);
    let empty = sheet::encode_empty(&key());
    let block = HEADER_LEN + 2 * RATE_LEN;
    let temperature = block + BLOCK_FIXED_LEN - 4 * VERTEX_COUNT;
    let mut vectors: Vec<(&str, u16, Vec<u8>)> = Vec::new();
    let mut add = |name: &'static str, code: u16, from: &[u8], f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = from.to_vec();
        f(&mut b);
        vectors.push((name, code, b));
    };
    let put = |b: &mut Vec<u8>, at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    add("too-short", codes::SHEET_TOO_SHORT, &empty, &|b| {
        b.truncate(HEADER_LEN - 1)
    });
    add("rates-short", codes::SHEET_TOO_SHORT, &raw, &|b| {
        b.truncate(HEADER_LEN + RATE_LEN)
    });
    add("bad-magic", codes::SHEET_BAD_MAGIC, &raw, &|b| b[3] = b'X');
    add("version-4", codes::SHEET_BAD_VERSION, &raw, &|b| b[4] = 4);
    add("flag-bit", codes::SHEET_RESERVED_NONZERO, &raw, &|b| {
        b[6] |= 8
    });
    let ends = sheet::encode_empty_ends(&key());
    add("ends-without-empty", codes::SHEET_ENDS, &ends, &|b| {
        b[6] &= !1
    });
    add("ends-version-1", codes::SHEET_ENDS, &ends, &|b| b[4] = 1);
    add("ends-on-tile", codes::SHEET_ENDS, &raw, &|b| b[6] |= 4);
    let v3 = sheet::encode_v3(&tile_v3(2), Compression::None);
    add("v3-block-len", codes::SHEET_BLOCK_LENGTH, &v3, &|b| {
        b[40..48].copy_from_slice(&(sheet::block_len(2) as u64).to_le_bytes())
    });
    add("reserved", codes::SHEET_RESERVED_NONZERO, &raw, &|b| {
        b[30] = 1
    });
    add("frame-id", codes::SHEET_KEY_MISMATCH, &raw, &|b| b[8] = 8);
    add("level", codes::SHEET_KEY_MISMATCH, &empty, &|b| b[17] = 4);
    add("empty-trailing", codes::SHEET_EMPTY_INVALID, &empty, &|b| {
        b.push(0)
    });
    add("empty-zstd", codes::SHEET_EMPTY_INVALID, &empty, &|b| {
        b[6] |= 2
    });
    add("empty-density", codes::SHEET_EMPTY_INVALID, &empty, &|b| {
        put(b, 32, &1.0f32.to_le_bytes())
    });
    add("empty-state", codes::SHEET_EMPTY_INVALID, &empty, &|b| {
        b[18] = 1
    });
    add("state-zero", codes::SHEET_STATE, &raw, &|b| b[18] = 0);
    add("state-3", codes::SHEET_STATE, &raw, &|b| b[18] = 3);
    add("rhythm-count", codes::SHEET_RHYTHM_COUNT, &raw, &|b| {
        b[19] = 17
    });
    add("density-zero", codes::SHEET_DENSITY, &raw, &|b| {
        put(b, 32, &0.0f32.to_le_bytes())
    });
    add("density-nan", codes::SHEET_DENSITY, &raw, &|b| {
        put(b, 32, &f32::NAN.to_le_bytes())
    });
    add(
        "refractive-index-below-1",
        codes::SHEET_REFRACTIVE_INDEX,
        &raw,
        &|b| put(b, 36, &0.75f32.to_le_bytes()),
    );
    add("rhythm-rate-zero", codes::SHEET_RHYTHM_RATE, &raw, &|b| {
        put(b, HEADER_LEN, &0.0f64.to_le_bytes())
    });
    add(
        "rhythm-rate-infinite",
        codes::SHEET_RHYTHM_RATE,
        &zstd,
        &|b| put(b, HEADER_LEN + RATE_LEN, &f64::INFINITY.to_le_bytes()),
    );
    add("rhythm-rates-equal", codes::SHEET_RHYTHM_RATE, &raw, &|b| {
        put(b, HEADER_LEN + RATE_LEN, &0.0005f64.to_le_bytes())
    });
    add(
        "rhythm-rates-descending",
        codes::SHEET_RHYTHM_RATE,
        &zstd,
        &|b| put(b, HEADER_LEN, &0.25f64.to_le_bytes()),
    );
    add("block-len", codes::SHEET_BLOCK_LENGTH, &raw, &|b| {
        b[40] ^= 1
    });
    add("block-short", codes::SHEET_BLOCK_LENGTH, &raw, &|b| {
        b.pop();
    });
    add(
        "rhythm-count-block",
        codes::SHEET_BLOCK_LENGTH,
        &raw,
        &|b| b[19] = 1,
    );
    add("zstd-truncated", codes::SHEET_BLOCK_LENGTH, &zstd, &|b| {
        b.truncate(b.len() - 4)
    });
    add("top-nan", codes::SHEET_TOP, &raw, &|b| {
        put(b, block + 4 * 70, &f32::NAN.to_le_bytes())
    });
    add("parent-top-infinite", codes::SHEET_TOP, &raw, &|b| {
        put(b, block + 4 * TOP_COUNT, &f32::NEG_INFINITY.to_le_bytes())
    });
    add(
        "temperature-negative",
        codes::SHEET_TEMPERATURE,
        &raw,
        &|b| put(b, temperature, &(-1.0f32).to_le_bytes()),
    );
    add("rhythm-term-nan", codes::SHEET_RHYTHM_TERM, &raw, &|b| {
        put(b, block + BLOCK_FIXED_LEN + 4, &f32::NAN.to_le_bytes())
    });
    add(
        "rhythm-sine-term-infinite",
        codes::SHEET_RHYTHM_TERM,
        &raw,
        &|b| {
            let at = block + BLOCK_FIXED_LEN + 4 * RHYTHM_COUNT + 8;
            put(b, at, &f32::NEG_INFINITY.to_le_bytes())
        },
    );
    add(
        "parent-rhythm-term-infinite",
        codes::SHEET_RHYTHM_TERM,
        &raw,
        &|b| {
            let at = b.len() - 4;
            put(b, at, &f32::INFINITY.to_le_bytes())
        },
    );

    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, code, bytes) in vectors {
        let file = format!("{code}-{name}.bin");
        assert_eq!(
            gx_core::validate_for_kind(KEY, &bytes, LayerKind::Sheet).map_err(|e| e.code),
            Err(code),
            "{name}"
        );
        assert!(
            index.insert(file.clone(), code).is_none(),
            "duplicate vector {file}"
        );
        out.push((format!("sheet/invalid/{file}"), bytes));
    }
    out.push((
        "sheet/invalid/index.json".into(),
        pretty(&json!({ "key": KEY, "vectors": index })),
    ));
    out
}

fn layer() -> Vec<File> {
    let cell = CellKey::new(7, 1, 0, 1, 0).expect("fixed key");
    let g = cell.geometry(Meters::new(2.0e7));
    let empty_cell = matter::encode(
        &Section::empty(cell, g.origin, g.edge).expect("empty section"),
        Compression::None,
    );
    let full: Section = crate::res1_hot_plasma();
    let full_cell = matter::encode(&full, Compression::None);
    let one_frame = Registry::new(
        gx_core::units::Seconds::new(0.0),
        vec![gx_module_frame::fixture_frame()],
    )
    .expect("valid registry");
    let sheet_tile = sheet::encode(&tile(2), Compression::Zstd);
    let sheet_empty = sheet::encode_empty(&key());
    let (plain, over, sh) = (0u8, 1u8, 2u8);
    let cases: Vec<(&str, String, Vec<u8>, u8, u16)> = vec![
        ("sheet-tile", KEY.into(), sheet_tile.clone(), sh, 0),
        ("sheet-empty", KEY.into(), sheet_empty.clone(), sh, 0),
        ("empty-cell", cell.to_string(), empty_cell.clone(), sh, 0),
        (
            "empty-registry",
            "registry".into(),
            registry::encode(&Registry::empty()),
            sh,
            0,
        ),
        (
            "empty-frame-record",
            "frame-7".into(),
            frame_record::encode(&FrameRecord::empty(7)),
            sh,
            0,
        ),
        (
            "sheet-under-plain",
            KEY.into(),
            sheet_tile.clone(),
            plain,
            codes::SHEET_NOT_SHEET_LAYER,
        ),
        (
            "sheet-empty-under-plain",
            KEY.into(),
            sheet_empty.clone(),
            plain,
            codes::SHEET_NOT_SHEET_LAYER,
        ),
        (
            "sheet-under-overlay",
            KEY.into(),
            sheet_tile,
            over,
            codes::SHEET_NOT_SHEET_LAYER,
        ),
        (
            "sheet-empty-under-overlay",
            KEY.into(),
            sheet_empty,
            over,
            codes::SHEET_NOT_SHEET_LAYER,
        ),
        (
            "surface-under-sheet",
            KEY.into(),
            surface::encode_empty(&key()),
            sh,
            codes::SHEET_LAYER_REFUSED,
        ),
        (
            "overlay-under-sheet",
            KEY.into(),
            overlay::encode_empty(&key()),
            sh,
            codes::SHEET_LAYER_REFUSED,
        ),
        (
            "section-under-sheet",
            full.key().to_string(),
            full_cell,
            sh,
            codes::SHEET_LAYER_REFUSED,
        ),
        (
            "registry-under-sheet",
            "registry".into(),
            registry::encode(&one_frame),
            sh,
            codes::SHEET_LAYER_REFUSED,
        ),
        (
            "frame-record-under-sheet",
            "frame-7".into(),
            frame_record::encode(&gx_module_frame::fixture_record()),
            sh,
            codes::SHEET_LAYER_REFUSED,
        ),
        (
            "surface-under-plain",
            KEY.into(),
            surface::encode_empty(&key()),
            plain,
            0,
        ),
        ("cell-under-plain", cell.to_string(), empty_cell, plain, 0),
    ];
    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, key, bytes, kind, code) in cases {
        let file = format!("{name}.bin");
        let k = LayerKind::from_number(i64::from(kind)).expect("kinds 0 to 2");
        assert_eq!(
            gx_core::validate_for_kind(&key, &bytes, k).map_err(|e| e.code),
            if code == 0 { Ok(()) } else { Err(code) },
            "{name}"
        );
        assert!(key.parse::<ChunkKey>().is_ok());
        index.insert(
            file.clone(),
            json!({ "key": key, "kind": kind, "code": code }),
        );
        out.push((format!("sheet/layer/{file}"), bytes));
    }
    out.push((
        "sheet/layer/index.json".into(),
        pretty(&json!({ "cases": index })),
    ));
    out
}

/// Every sheet tile vector file.
pub fn files() -> Vec<File> {
    let mut out = valid();
    out.extend(invalid());
    out.extend(layer());
    out
}
