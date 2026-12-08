//! Checks the sheet tile conformance vectors under `conformance/sheet/`
//! (`matter-format.md` section 13, `client-compute.md` section 2.2).
//!
//! Every valid tile must validate under its key through [`sheet::validate`],
//! the top-level validator, `gx_validate`, and `gx_validate_kind` with a
//! sheet layer, and decode and re-encode to the same bytes (version 3
//! through [`sheet::encode_v3`], with albedo values that are not multiples
//! of 257, and the tiles flagged ENDS through [`sheet::encode_empty_ends`]);
//! [`sheet::ends`] and `gx_sheet_ends` must be true exactly for the tiles
//! flagged ENDS. Every file in `invalid/index.json` must fail with its code
//! under a sheet layer, and every code from 1061 to 1075 and 1079 must have
//! a file. Every case of
//! `layer/index.json` must give its code through [`validate_for_kind`] and
//! `gx_validate_kind`, and codes 1076 and 1077 must each have a case.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gx_core::key::{ChunkKey, SurfaceKey};
use gx_core::matter::Compression;
use gx_core::sheet::{self, Sheet, FLAG_ZSTD};
use gx_core::{
    gx_sheet_ends, gx_validate, gx_validate_kind, validate, validate_for_kind, LayerKind,
};
use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/sheet")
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
    assert!(tiles.len() >= 7);
    let mut counts = BTreeSet::new();
    let mut versions3 = 0;
    for (file, want) in tiles {
        let key = want["key"].as_str().unwrap();
        let bytes = read(&format!("valid/{file}"));
        let k = surface_key(key);
        assert_eq!(validate(key, &bytes), Ok(()), "{file}");
        assert_eq!(ffi_validate(key, &bytes), 0, "{file}");
        assert_eq!(ffi_kind(key, &bytes, 2), 0, "{file}");
        assert_eq!(ffi_kind(key, &bytes, 0), 1077, "{file}");
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        let ends = sheet::ends(&bytes);
        // SAFETY: the pointer is valid for its length.
        assert_eq!(
            unsafe { gx_sheet_ends(bytes.as_ptr(), bytes.len()) },
            i32::from(ends),
            "{file}"
        );
        assert_eq!(ends, file.starts_with("ends"), "{file}");
        match sheet::decode(&k, &bytes).expect(file) {
            Sheet::Empty(e) if ends => {
                let mut want = sheet::encode_empty_ends(&e);
                want[4..6].copy_from_slice(&version.to_le_bytes());
                assert_eq!(want, bytes, "{file}");
            }
            Sheet::Empty(e) => assert_eq!(sheet::encode_empty(&e), bytes),
            Sheet::Tile(t) => {
                assert_eq!(
                    t.rhythm_rates.len() as u64,
                    want["rhythms"].as_u64().unwrap()
                );
                counts.insert(t.rhythm_rates.len());
                let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
                let c = if flags & FLAG_ZSTD != 0 {
                    Compression::Zstd
                } else {
                    Compression::None
                };
                if version == sheet::VERSION_ALBEDO_16 {
                    assert_eq!(sheet::encode_v3(&t, c), bytes, "{file}");
                    assert!(t.albedo.iter().flatten().any(|&v| !v.is_multiple_of(257)));
                    versions3 += 1;
                } else {
                    assert_eq!(sheet::encode(&t, c), bytes, "{file}");
                }
            }
        }
    }
    assert_eq!(counts, [0, 2, 16].into_iter().collect());
    assert_eq!(versions3, 2);
}

#[test]
fn invalid_tiles() {
    let index = read_json("invalid/index.json");
    let key = index["key"].as_str().unwrap();
    let mut seen = BTreeSet::new();
    for (file, code) in index["vectors"].as_object().unwrap() {
        let code = code.as_u64().unwrap() as u16;
        let bytes = read(&format!("invalid/{file}"));
        assert_eq!(ffi_kind(key, &bytes, 2), i32::from(code), "{file}");
        assert_eq!(
            validate_for_kind(key, &bytes, LayerKind::Sheet)
                .unwrap_err()
                .code,
            code,
            "{file}"
        );
        assert_eq!(
            sheet::validate(&surface_key(key), &bytes).unwrap_err().code,
            code,
            "{file}"
        );
        // Under `gx_validate` bytes with the `3GSH` magic are a sheet tile.
        if sheet::is_sheet(&bytes) {
            assert_eq!(ffi_validate(key, &bytes), i32::from(code), "{file}");
        }
        seen.insert(code);
    }
    assert_eq!(seen, (1061..=1075).chain([1079]).collect());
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
        seen.insert(code);
    }
    assert!(seen.contains(&1076) && seen.contains(&1077) && seen.contains(&0));
}

#[test]
fn kind_ffi_rules() {
    let bytes = read("valid/empty.bin");
    let key = "s-7-2-3-5-6";
    for kind in [-1, 3, i32::MAX] {
        assert_eq!(ffi_kind(key, &bytes, kind), 1078, "{kind}");
    }
    // SAFETY: null pointers with non-zero lengths are the cases under test.
    unsafe {
        assert_eq!(
            gx_validate_kind(
                core::ptr::null(),
                3,
                core::ptr::null(),
                0,
                2,
                core::ptr::null_mut(),
                0
            ),
            207
        );
        assert_eq!(
            gx_validate_kind(
                b"registry".as_ptr(),
                8,
                core::ptr::null(),
                4,
                2,
                core::ptr::null_mut(),
                0
            ),
            106
        );
    }
}
