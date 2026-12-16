//! Gas tile conformance vectors, written under `gas/` (`matter-format.md`
//! section 14, `client-compute.md` section 2.2).
//!
//! - `valid/NAME.bin` is a valid gas tile: 2 heights and 32 heights, a
//!   density of 0 at some heights, each compressed and not, the empty tile,
//!   and the empty tile flagged ENDS. `valid/index.json` maps each file to
//!   the key it validates under and its height count.
//! - `invalid/CODE-RULE.bin` breaks exactly one rule of section 14.7 (codes
//!   1091 to 1105) and is checked with `gas::validate` and, when it starts
//!   with the magic `3GSG`, under a sheet layer (`gx_validate_kind` with
//!   `kind` 2); the file with another magic is a sheet tile to the dispatch
//!   by magic. `invalid/index.json` gives the key every file is
//!   validated under and maps each file name to its code.
//! - `layer/NAME.bin` with `layer/index.json` are layer kind cases
//!   (`gx_validate_kind`): each names its key, the layer kind (0 plain, 1
//!   overlay, 2 sheet), and the expected code (0 for accepted, 1106 for a
//!   gas tile refused).
//! - `eval/density.json` names one valid tile and lists points `(i, j,
//!   height)` with the density `gx_core::gas::density_at` gives there
//!   (section 14.3), every value exact.
//!
//! Every value is made up.

use std::collections::BTreeMap;

use gx_core::error::codes;
use gx_core::gas::{self, Gas, GasTile, HEADER_LEN, VERTEX_COUNT};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::Compression;
use gx_core::validate::LayerKind;
use serde_json::json;

use crate::{pretty, File};

/// The key every vector is validated under.
const KEY: &str = "s-5-3-2-1-2";

fn key() -> SurfaceKey {
    SurfaceKey::new(5, 3, 2, 1, 2).expect("fixed key")
}

/// A tile of `m` heights, from -120 m in steps that widen with height. With
/// `zero_at` the density is 0 at every height index in the list.
fn tile(m: usize, zero_at: &[usize]) -> GasTile {
    let heights = (0..m)
        .map(|k| -120.0 + 250.0 * k as f32 + 12.5 * (k * k) as f32)
        .collect();
    let mut density = Vec::with_capacity(m * VERTEX_COUNT);
    for k in 0..m {
        for n in 0..VERTEX_COUNT {
            let (i, j) = (n % 65, n / 65);
            let d = if zero_at.contains(&k) {
                0.0
            } else {
                (1.75 + 0.03125 * i as f32 - 0.0078125 * j as f32 + 0.25 * ((i + j) % 7) as f32)
                    * 0.75f32.powi(k as i32)
            };
            density.push(d);
        }
    }
    GasTile {
        key: key(),
        attenuation: [0.0625, 0.1875, 0.4375],
        albedo: [0.625, 0.8125, 0.96875],
        forward: -0.125 + 0.0625 * m as f32 / 2.0,
        temperature: 233.25,
        heights,
        density,
    }
}

fn valid() -> Vec<File> {
    let mut files: Vec<(String, usize, Vec<u8>)> = Vec::new();
    for (name, m, zero) in [
        ("heights-2", 2usize, &[][..]),
        ("heights-32", 32, &[][..]),
        ("zero-density", 6, &[2usize, 5][..]),
    ] {
        for (suffix, c) in [("raw", Compression::None), ("zstd", Compression::Zstd)] {
            files.push((
                format!("{name}-{suffix}"),
                m,
                gas::encode(&tile(m, zero), c),
            ));
        }
    }
    files.push(("empty".into(), 0, gas::encode_empty(&key())));
    files.push(("ends".into(), 0, gas::encode_empty_ends(&key())));
    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, m, bytes) in files {
        let file = format!("{name}.bin");
        assert_eq!(gx_core::validate(KEY, &bytes), Ok(()), "{name}");
        index.insert(file.clone(), json!({ "key": KEY, "heights": m }));
        out.push((format!("gas/valid/{file}"), bytes));
    }
    out.push((
        "gas/valid/index.json".into(),
        pretty(&json!({ "tiles": index })),
    ));
    out
}

fn invalid() -> Vec<File> {
    let raw = gas::encode(&tile(3, &[]), Compression::None);
    let zstd = gas::encode(&tile(3, &[]), Compression::Zstd);
    let empty = gas::encode_empty(&key());
    let block = HEADER_LEN + 3 * gas::HEIGHT_LEN;
    let mut vectors: Vec<(&str, u16, Vec<u8>)> = Vec::new();
    let mut add = |name: &'static str, code: u16, from: &[u8], f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = from.to_vec();
        f(&mut b);
        vectors.push((name, code, b));
    };
    let put = |b: &mut Vec<u8>, at: usize, v: f32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    add("too-short", codes::GAS_TOO_SHORT, &empty, &|b| {
        b.truncate(HEADER_LEN - 1)
    });
    add("heights-short", codes::GAS_TOO_SHORT, &raw, &|b| {
        b.truncate(HEADER_LEN + 4)
    });
    add("bad-magic", codes::GAS_BAD_MAGIC, &raw, &|b| b[3] = b'X');
    add("version-2", codes::GAS_BAD_VERSION, &raw, &|b| b[4] = 2);
    add("flag-bit", codes::GAS_RESERVED_NONZERO, &raw, &|b| {
        b[6] |= 8
    });
    add("reserved-byte", codes::GAS_RESERVED_NONZERO, &raw, &|b| {
        b[19] = 1
    });
    add("reserved-word", codes::GAS_RESERVED_NONZERO, &raw, &|b| {
        b[30] = 1
    });
    add("reserved-tail", codes::GAS_RESERVED_NONZERO, &empty, &|b| {
        b[80] = 1
    });
    add("ends-on-tile", codes::GAS_ENDS, &raw, &|b| b[6] |= 4);
    add("frame-id", codes::GAS_KEY_MISMATCH, &raw, &|b| b[8] = 6);
    add("x", codes::GAS_KEY_MISMATCH, &empty, &|b| b[20] = 7);
    add("empty-trailing", codes::GAS_EMPTY_INVALID, &empty, &|b| {
        b.push(0)
    });
    add("empty-zstd", codes::GAS_EMPTY_INVALID, &empty, &|b| {
        b[6] |= 2
    });
    add("empty-heights", codes::GAS_EMPTY_INVALID, &empty, &|b| {
        b[18] = 2
    });
    add(
        "empty-temperature",
        codes::GAS_EMPTY_INVALID,
        &empty,
        &|b| put(b, 60, 1.5),
    );
    add("height-count-1", codes::GAS_HEIGHT_COUNT, &raw, &|b| {
        b[18] = 1
    });
    add("height-count-33", codes::GAS_HEIGHT_COUNT, &raw, &|b| {
        b[18] = 33
    });
    add("attenuation-negative", codes::GAS_ATTENUATION, &raw, &|b| {
        put(b, 36, -0.25)
    });
    add("attenuation-nan", codes::GAS_ATTENUATION, &zstd, &|b| {
        put(b, 40, f32::NAN)
    });
    add("albedo-above-1", codes::GAS_ALBEDO, &raw, &|b| {
        put(b, 48, 1.25)
    });
    add("albedo-negative", codes::GAS_ALBEDO, &raw, &|b| {
        put(b, 44, -0.5)
    });
    add("forward-1", codes::GAS_FORWARD, &raw, &|b| put(b, 56, 1.0));
    add("forward-minus-1", codes::GAS_FORWARD, &raw, &|b| {
        put(b, 56, -1.0)
    });
    add("temperature-negative", codes::GAS_TEMPERATURE, &raw, &|b| {
        put(b, 60, -2.0)
    });
    add("height-nan", codes::GAS_HEIGHTS, &raw, &|b| {
        put(b, HEADER_LEN + 4, f32::NAN)
    });
    add("heights-equal", codes::GAS_HEIGHTS, &raw, &|b| {
        put(b, HEADER_LEN + 4, -120.0)
    });
    add("heights-descending", codes::GAS_HEIGHTS, &zstd, &|b| {
        put(b, HEADER_LEN, 5000.0)
    });
    add("block-len", codes::GAS_BLOCK_LENGTH, &raw, &|b| b[64] ^= 1);
    add("block-short", codes::GAS_BLOCK_LENGTH, &raw, &|b| {
        b.pop();
    });
    add("height-count-block", codes::GAS_BLOCK_LENGTH, &raw, &|b| {
        b[18] = 2
    });
    add("zstd-truncated", codes::GAS_BLOCK_LENGTH, &zstd, &|b| {
        b.truncate(b.len() - 4)
    });
    add("density-negative", codes::GAS_DENSITY, &raw, &|b| {
        put(b, block + 4 * 70, -0.5)
    });
    add("density-infinite", codes::GAS_DENSITY, &raw, &|b| {
        let at = b.len() - 4;
        put(b, at, f32::INFINITY)
    });

    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, code, bytes) in vectors {
        let file = format!("{code}-{name}.bin");
        assert_eq!(
            gas::validate(&key(), &bytes).map_err(|e| e.code),
            Err(code),
            "{name}"
        );
        // A file without the `3GSG` magic is not a gas tile to the
        // dispatch by magic: it reaches its code through `gas::validate`
        // alone.
        if gas::is_gas(&bytes) {
            assert_eq!(
                gx_core::validate_for_kind(KEY, &bytes, LayerKind::Sheet).map_err(|e| e.code),
                Err(code),
                "{name}"
            );
        }
        assert!(
            index.insert(file.clone(), code).is_none(),
            "duplicate vector {file}"
        );
        out.push((format!("gas/invalid/{file}"), bytes));
    }
    out.push((
        "gas/invalid/index.json".into(),
        pretty(&json!({ "key": KEY, "vectors": index })),
    ));
    out
}

fn layer() -> Vec<File> {
    let full = gas::encode(&tile(2, &[]), Compression::Zstd);
    let empty = gas::encode_empty(&key());
    let ends = gas::encode_empty_ends(&key());
    let (plain, over, sh) = (0u8, 1u8, 2u8);
    let refused = codes::GAS_NOT_SHEET_LAYER;
    let cases: Vec<(&str, &[u8], u8, u16)> = vec![
        ("gas-under-sheet", &full, sh, 0),
        ("gas-empty-under-sheet", &empty, sh, 0),
        ("gas-ends-under-sheet", &ends, sh, 0),
        ("gas-under-plain", &full, plain, refused),
        ("gas-empty-under-plain", &empty, plain, refused),
        ("gas-under-overlay", &full, over, refused),
        ("gas-empty-under-overlay", &empty, over, refused),
    ];
    let mut index = BTreeMap::new();
    let mut out = Vec::new();
    for (name, bytes, kind, code) in cases {
        let file = format!("{name}.bin");
        let k = LayerKind::from_number(i64::from(kind)).expect("kinds 0 to 2");
        assert_eq!(
            gx_core::validate_for_kind(KEY, bytes, k).map_err(|e| e.code),
            if code == 0 { Ok(()) } else { Err(code) },
            "{name}"
        );
        assert!(KEY.parse::<ChunkKey>().is_ok());
        index.insert(
            file.clone(),
            json!({ "key": KEY, "kind": kind, "code": code }),
        );
        out.push((format!("gas/layer/{file}"), bytes.to_vec()));
    }
    out.push((
        "gas/layer/index.json".into(),
        pretty(&json!({ "cases": index })),
    ));
    out
}

/// The tile of the evaluation vectors and its file under `gas/`.
const EVAL_TILE: &str = "valid/zero-density-zstd.bin";

fn eval() -> Vec<File> {
    let bytes = gas::encode(&tile(6, &[2, 5]), Compression::Zstd);
    let Ok(Gas::Tile(t)) = gas::decode(&key(), &bytes) else {
        panic!("the evaluation tile is valid");
    };
    let h = |k: usize| f64::from(t.heights[k]);
    // Places on vertices, inside quads, and on the edges; heights below the
    // first, at each stored height, between heights (both above 0, and
    // beside a height with no gas), at the last, and above it.
    let places = [
        (0.0, 0.0),
        (64.0, 64.0),
        (0.0, 64.0),
        (17.0, 40.0),
        (17.25, 40.75),
        (3.5, 63.125),
        (63.9375, 0.5),
        (31.3, 7.7),
    ];
    let mut heights = vec![h(0) - 500.0, h(0) - 0.5];
    for k in 0..t.heights.len() {
        heights.push(h(k));
    }
    for k in 0..t.heights.len() - 1 {
        heights.push(h(k) + 0.375 * (h(k + 1) - h(k)));
    }
    heights.push(h(5) + 0.001);
    heights.push(h(5) + 1000.0);
    let mut points = Vec::new();
    for &(i, j) in &places {
        for &height in &heights {
            let density = gas::density_at(&t, i, j, height);
            points.push(json!({ "i": i, "j": j, "height": height, "density": density }));
        }
    }
    vec![(
        "gas/eval/density.json".into(),
        pretty(&json!({ "key": KEY, "tile": EVAL_TILE, "points": points })),
    )]
}

/// Every gas tile vector file.
pub fn files() -> Vec<File> {
    let mut out = valid();
    out.extend(invalid());
    out.extend(layer());
    out.extend(eval());
    out
}
