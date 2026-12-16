//! Checks the gas tile conformance vectors under `conformance/gas/`
//! (`matter-format.md` section 14, `client-compute.md` section 2.2).
//!
//! Every valid tile must validate under its key through [`gas::validate`],
//! the top-level validator, `gx_validate`, and `gx_validate_kind` with a
//! sheet layer, be refused under a plain layer with 1106, and decode and
//! re-encode to the same bytes; [`gas::ends`] and `gx_gas_ends` must be
//! true exactly for the tile flagged ENDS. Every file in
//! `invalid/index.json` must fail with its code through [`gas::validate`]
//! and, when it starts with `3GSG`, through `gx_validate` and under a sheet
//! layer, and every code from 1091 to 1105 must have a file. Every case of
//! `layer/index.json` must give its code through [`validate_for_kind`] and
//! `gx_validate_kind`, and 1106 must have a case. Every point of
//! `eval/density.json` must give its density through
//! [`gas::density_at`], bit for bit.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gx_core::gas::{self, Gas, FLAG_ZSTD};
use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::Compression;
use gx_core::{gx_gas_ends, gx_validate, gx_validate_kind, validate, validate_for_kind, LayerKind};
use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/gas")
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(root().join(rel)).expect(rel)
}

fn read_json(rel: &str) -> Value {
    serde_json::from_slice(&read(rel)).expect("JSON")
}

fn surface_key(key: &str) -> SurfaceKey {
    match key.parse::<ChunkKey>().expect("key") {
        ChunkKey::Surface(k) => k,
        other => panic!("{other} is not a surface key"),
    }
}

fn ffi_validate(key: &str, bytes: &[u8]) -> i32 {
    // SAFETY: every pointer is valid for its length; no error buffer.
    unsafe {
        gx_validate(
            key.as_ptr(),
            key.len(),
            bytes.as_ptr(),
            bytes.len(),
            core::ptr::null_mut(),
            0,
        )
    }
}

fn ffi_kind(key: &str, bytes: &[u8], kind: i32) -> i32 {
    let mut buf = [0u8; 64];
    // SAFETY: every pointer is valid for its length.
    unsafe {
        gx_validate_kind(
            key.as_ptr(),
            key.len(),
            bytes.as_ptr(),
            bytes.len(),
            kind,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    }
}

#[test]
fn valid_tiles() {
    let index = read_json("valid/index.json");
    let tiles = index["tiles"].as_object().unwrap();
    assert_eq!(tiles.len(), 8);
    let mut counts = BTreeSet::new();
    let mut zero = 0;
    for (file, want) in tiles {
        let key = want["key"].as_str().unwrap();
        let bytes = read(&format!("valid/{file}"));
        let k = surface_key(key);
        assert_eq!(validate(key, &bytes), Ok(()), "{file}");
        assert_eq!(ffi_validate(key, &bytes), 0, "{file}");
        assert_eq!(ffi_kind(key, &bytes, 2), 0, "{file}");
        assert_eq!(ffi_kind(key, &bytes, 0), 1106, "{file}");
        assert_eq!(ffi_kind(key, &bytes, 1), 1106, "{file}");
        let ends = gas::ends(&bytes);
        // SAFETY: the pointer is valid for its length.
        assert_eq!(
            unsafe { gx_gas_ends(bytes.as_ptr(), bytes.len()) },
            i32::from(ends),
            "{file}"
        );
        assert_eq!(ends, file.starts_with("ends"), "{file}");
        match gas::decode(&k, &bytes).expect(file) {
            Gas::Empty { key, ends: true } => {
                assert_eq!(gas::encode_empty_ends(&key), bytes)
            }
            Gas::Empty { key, ends: false } => assert_eq!(gas::encode_empty(&key), bytes),
            Gas::Tile(t) => {
                assert_eq!(t.heights.len() as u64, want["heights"].as_u64().unwrap());
                counts.insert(t.heights.len());
                if t.density.contains(&0.0) {
                    zero += 1;
                }
                let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
                let c = if flags & FLAG_ZSTD != 0 {
                    Compression::Zstd
                } else {
                    Compression::None
                };
                assert_eq!(gas::encode(&t, c), bytes, "{file}");
            }
        }
    }
    assert_eq!(counts, [2, 6, 32].into_iter().collect());
    assert_eq!(zero, 2);
}

#[test]
fn invalid_tiles() {
    let index = read_json("invalid/index.json");
    let key = index["key"].as_str().unwrap();
    let mut seen = BTreeSet::new();
    for (file, code) in index["vectors"].as_object().unwrap() {
        let code = code.as_u64().unwrap() as u16;
        let bytes = read(&format!("invalid/{file}"));
        assert_eq!(
            gas::validate(&surface_key(key), &bytes).unwrap_err().code,
            code,
            "{file}"
        );
        if gas::is_gas(&bytes) {
            assert_eq!(ffi_kind(key, &bytes, 2), i32::from(code), "{file}");
            assert_eq!(ffi_validate(key, &bytes), i32::from(code), "{file}");
            assert_eq!(
                validate_for_kind(key, &bytes, LayerKind::Sheet)
                    .unwrap_err()
                    .code,
                code,
                "{file}"
            );
        }
        seen.insert(code);
    }
    assert_eq!(seen, (1091..=1105).collect());
}

#[test]
fn layer_cases() {
    let index = read_json("layer/index.json");
    let mut seen = BTreeSet::new();
    for (file, case) in index["cases"].as_object().unwrap() {
        let key = case["key"].as_str().unwrap();
        let kind = case["kind"].as_i64().unwrap();
        let code = case["code"].as_u64().unwrap() as u16;
        let bytes = read(&format!("layer/{file}"));
        let k = LayerKind::from_number(kind).unwrap();
        let got = validate_for_kind(key, &bytes, k).map_err(|e| e.code);
        assert_eq!(got, if code == 0 { Ok(()) } else { Err(code) }, "{file}");
        assert_eq!(
            ffi_kind(key, &bytes, kind as i32),
            i32::from(code),
            "{file}"
        );
        seen.insert((kind, code));
    }
    assert!(seen.contains(&(0, 1106)) && seen.contains(&(1, 1106)) && seen.contains(&(2, 0)));
}

#[test]
fn density_points() {
    let eval = read_json("eval/density.json");
    let key = surface_key(eval["key"].as_str().unwrap());
    let bytes = read(eval["tile"].as_str().unwrap());
    let Gas::Tile(t) = gas::decode(&key, &bytes).unwrap() else {
        panic!("the evaluation tile has a block");
    };
    let points = eval["points"].as_array().unwrap();
    assert!(points.len() >= 100);
    let mut zero = 0;
    for p in points {
        let f = |name: &str| p[name].as_f64().unwrap();
        let got = gas::density_at(&t, f("i"), f("j"), f("height"));
        assert_eq!(got.to_bits(), f("density").to_bits(), "{p}");
        if got == 0.0 {
            zero += 1;
        }
    }
    assert!(zero > 0);
}

#[test]
fn ends_ffi_null() {
    // SAFETY: a null pointer is the case under test.
    assert_eq!(unsafe { gx_gas_ends(core::ptr::null(), 3) }, 0);
}
