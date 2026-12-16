//! The top-level validator: one submitted section under one chunk key.
//!
//! Implements `matter-format.md` section 4 as the hub runs it on a
//! submission, including step 3, the dispatch by key between a matter
//! section, a frame registry, a surface tile (section 10), an overlay tile
//! (section 12), a sheet tile (section 13), or a gas tile (section 14)
//! chosen by magic, and a frame record (section 11). The C ABI's
//! `gx_validate` and the WebAssembly `validate` export are thin wrappers over
//! [`validate`].
//!
//! [`validate_for_kind`] adds the rules of `matter-format.md` sections 12.5,
//! 13.6, and 14.7 and `client-compute.md` section 2.2 that depend on the
//! layer's [`LayerKind`]: an overlay layer answers surface keys with overlay
//! tiles and a sheet layer with sheet tiles or gas tiles, both answer every
//! other key with nothing, and no other layer emits overlay, sheet, or gas
//! tiles. The C ABI's
//! `gx_validate_kind` and the WebAssembly `validate_kind` export wrap it;
//! [`validate_for_layer`], wrapped by `gx_validate_layer` and
//! `validate_layer`, is the same check for the plain and overlay kinds.

use crate::error::{codes, ValidationError};
use crate::key::ChunkKey;
use crate::{frame_record, gas, matter, overlay, registry, sheet, surface};

/// Validates `bytes` submitted under the chunk key string `key`.
///
/// Parses `key` per section 2; a key that does not parse fails with 206
/// (`KEY_MALFORMED`). If the key is `registry`, the bytes are checked with
/// [`registry::validate`] (codes 601 to 625). Otherwise they are checked with
/// [`matter::validate`] against the cell key (codes 101 to 526). A surface
/// tile key checks bytes that start with `3GSO` with [`overlay::validate`]
/// (1051 to 1057), bytes that start with `3GSH` with [`sheet::validate`]
/// (1061 to 1075), bytes that start with `3GSG` with [`gas::validate`]
/// (1091 to 1105), and any other bytes with [`surface::validate`] (980 to
/// 990), and a `frame-` key checks them with [`frame_record::validate`]
/// (1021 to 1029, `matter-format.md` section 11.3). Reports the first
/// failing rule.
pub fn validate(key: &str, bytes: &[u8]) -> Result<(), ValidationError> {
    match parse(key)? {
        ChunkKey::Registry => registry::validate(bytes),
        ChunkKey::Cell(cell) => matter::validate(&cell, bytes),
        ChunkKey::Surface(tile) if overlay::is_overlay(bytes) => overlay::validate(&tile, bytes),
        ChunkKey::Surface(tile) if sheet::is_sheet(bytes) => sheet::validate(&tile, bytes),
        ChunkKey::Surface(tile) if gas::is_gas(bytes) => gas::validate(&tile, bytes),
        ChunkKey::Surface(tile) => surface::validate(&tile, bytes),
        ChunkKey::Frame(id) => frame_record::validate(id, bytes),
    }
}

fn parse(key: &str) -> Result<ChunkKey, ValidationError> {
    key.parse::<ChunkKey>()
        .map_err(|e| ValidationError::new(codes::KEY_MALFORMED, format!("key: {e}")))
}

/// The kind of layer a submission comes from (`client-compute.md` section
/// 2.2): what it may emit under each key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    /// A layer that is neither an overlay nor a sheet layer: surface tiles
    /// under surface keys, and any section, registry, or frame record.
    Plain,
    /// An overlay layer (`matter-format.md` section 12): overlay tiles under
    /// surface keys and nothing else.
    Overlay,
    /// A sheet layer (`matter-format.md` sections 13 and 14): sheet tiles
    /// or gas tiles under surface keys and nothing else.
    Sheet,
}

impl LayerKind {
    /// The kind numbered `n` in the C ABI and the WebAssembly binding: 0
    /// plain, 1 overlay, 2 sheet. Any other value fails with 1078
    /// (`LAYER_KIND_UNKNOWN`).
    pub fn from_number(n: i64) -> Result<LayerKind, ValidationError> {
        match n {
            0 => Ok(LayerKind::Plain),
            1 => Ok(LayerKind::Overlay),
            2 => Ok(LayerKind::Sheet),
            _ => Err(ValidationError::new(
                codes::LAYER_KIND_UNKNOWN,
                format!("layer kind {n}, 0 (plain), 1 (overlay), or 2 (sheet)"),
            )),
        }
    }
}

/// Validates `bytes` submitted under the chunk key string `key` by a layer
/// that is an overlay layer when `overlay` is true (`matter-format.md`
/// section 12.5, `client-compute.md` section 2.2): [`validate_for_kind`]
/// with [`LayerKind::Overlay`] or [`LayerKind::Plain`].
pub fn validate_for_layer(key: &str, bytes: &[u8], overlay: bool) -> Result<(), ValidationError> {
    let kind = if overlay {
        LayerKind::Overlay
    } else {
        LayerKind::Plain
    };
    validate_for_kind(key, bytes, kind)
}

/// Validates `bytes` submitted under the chunk key string `key` by a layer
/// of `kind` (`matter-format.md` sections 12.5, 13.6, and 14.7,
/// `client-compute.md` section 2.2).
///
/// - [`LayerKind::Plain`]: an overlay tile under a surface key fails with
///   1059 (`OVERLAY_NOT_OVERLAY_LAYER`), a sheet tile with 1077
///   (`SHEET_NOT_SHEET_LAYER`), a gas tile with 1106
///   (`GAS_NOT_SHEET_LAYER`), and every other submission is checked as
///   [`validate`] does.
/// - [`LayerKind::Overlay`]: a surface key takes only an overlay tile, empty
///   or not ([`overlay::validate`]; a `3GSF` surface tile fails with 1058,
///   a sheet tile with 1077, a gas tile with 1106), a cell key only the empty matter section,
///   `registry` only the empty registry, and a `frame-` key only the empty
///   frame record: bytes that fail their format report its code, and valid
///   bytes that are not empty fail with 1058 (`OVERLAY_LAYER_REFUSED`).
/// - [`LayerKind::Sheet`]: a surface key takes only a sheet tile or a gas
///   tile, empty or not ([`sheet::validate`], [`gas::validate`]; a surface
///   or overlay tile fails with 1076, `SHEET_LAYER_REFUSED`), and every other key only its empty answer, as
///   for an overlay layer but failing with 1076.
pub fn validate_for_kind(key: &str, bytes: &[u8], kind: LayerKind) -> Result<(), ValidationError> {
    let key = parse(key)?;
    let not_sheet_layer = || {
        Err(ValidationError::new(
            codes::SHEET_NOT_SHEET_LAYER,
            "a sheet tile from a layer that is not a sheet layer",
        ))
    };
    let gas_not_sheet_layer = || {
        Err(ValidationError::new(
            codes::GAS_NOT_SHEET_LAYER,
            "a gas tile from a layer that is not a sheet layer",
        ))
    };
    let (refused_code, layer) = match kind {
        LayerKind::Plain => {
            return match key {
                ChunkKey::Surface(_) if overlay::is_overlay(bytes) => Err(ValidationError::new(
                    codes::OVERLAY_NOT_OVERLAY_LAYER,
                    "an overlay tile from a layer that is not an overlay layer",
                )),
                ChunkKey::Surface(_) if sheet::is_sheet(bytes) => not_sheet_layer(),
                ChunkKey::Surface(_) if gas::is_gas(bytes) => gas_not_sheet_layer(),
                ChunkKey::Surface(tile) => surface::validate(&tile, bytes),
                ChunkKey::Registry => registry::validate(bytes),
                ChunkKey::Cell(cell) => matter::validate(&cell, bytes),
                ChunkKey::Frame(id) => frame_record::validate(id, bytes),
            };
        }
        LayerKind::Overlay => (codes::OVERLAY_LAYER_REFUSED, "an overlay layer"),
        LayerKind::Sheet => (codes::SHEET_LAYER_REFUSED, "a sheet layer"),
    };
    let refused = |what: &str| {
        Err(ValidationError::new(
            refused_code,
            format!("{layer} emits {what}"),
        ))
    };
    let magic = |m: [u8; 4]| bytes.len() >= 4 && bytes[0..4] == m;
    match key {
        ChunkKey::Surface(tile) if kind == LayerKind::Overlay => {
            if magic(surface::MAGIC) {
                refused("only overlay tiles under surface keys, not surface tiles")
            } else if sheet::is_sheet(bytes) {
                not_sheet_layer()
            } else if gas::is_gas(bytes) {
                gas_not_sheet_layer()
            } else {
                overlay::validate(&tile, bytes)
            }
        }
        ChunkKey::Surface(tile) => {
            if magic(surface::MAGIC) || overlay::is_overlay(bytes) {
                refused("only sheet tiles and gas tiles under surface keys")
            } else if gas::is_gas(bytes) {
                gas::validate(&tile, bytes)
            } else {
                sheet::validate(&tile, bytes)
            }
        }
        ChunkKey::Registry => {
            if registry::decode(bytes)?.is_empty() {
                Ok(())
            } else {
                refused("only the empty registry")
            }
        }
        ChunkKey::Cell(cell) => {
            if matter::decode(&cell, bytes)?.is_empty() {
                Ok(())
            } else {
                refused("only empty matter sections under cell keys")
            }
        }
        ChunkKey::Frame(id) => {
            frame_record::validate(id, bytes)?;
            if frame_record::decode(bytes)?.empty {
                Ok(())
            } else {
                refused("only empty frame records")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::CellKey;
    use crate::matter::{Compression, Section};
    use crate::registry::Registry;
    use crate::units::Meters;

    fn matter_bytes() -> Vec<u8> {
        let key = CellKey::new(7, 3, 1, 2, 5).unwrap();
        let g = key.geometry(Meters::new(8.0));
        matter::encode(
            &Section::empty(key, g.origin, g.edge).unwrap(),
            Compression::None,
        )
    }

    #[test]
    fn dispatches_by_key() {
        let m = matter_bytes();
        let r = registry::encode(&Registry::empty());
        assert_eq!(validate("7-3-1-2-5", &m), Ok(()));
        assert_eq!(validate("registry", &r), Ok(()));
        assert_eq!(
            validate("registry", &m).unwrap_err().code,
            codes::REGISTRY_BAD_MAGIC
        );
        assert_eq!(
            validate("7-3-1-2-4", &m).unwrap_err().code,
            codes::CELL_Z_MISMATCH
        );
        // An empty registry is 24 bytes, shorter than a matter header.
        assert_eq!(
            validate("7-3-1-2-5", &r).unwrap_err().code,
            codes::HEADER_TOO_SHORT
        );
    }

    #[test]
    fn frame_keys_validate_frame_records() {
        let b = frame_record::encode(&frame_record::FrameRecord::empty(3));
        assert_eq!(validate("frame-3", &b), Ok(()));
        assert_eq!(
            validate("frame-43", &b).unwrap_err().code,
            codes::FRAME_RECORD_ID_MISMATCH
        );
        assert_eq!(
            validate("frame-3", &matter_bytes()).unwrap_err().code,
            codes::FRAME_RECORD_LENGTH
        );
        assert_eq!(
            validate("frame-03", &b).unwrap_err().code,
            codes::KEY_MALFORMED
        );
    }

    #[test]
    fn surface_keys_dispatch_on_magic() {
        use crate::key::SurfaceKey;
        let k = SurfaceKey::new(7, 1, 0, 0, 0).unwrap();
        let o = overlay::encode_empty(&k);
        let s = surface::encode_empty(&k);
        assert_eq!(validate("s-7-1-0-0-0", &o), Ok(()));
        assert_eq!(validate("s-7-1-0-0-0", &s), Ok(()));
        assert_eq!(
            validate("s-7-2-0-0-0", &o).unwrap_err().code,
            codes::OVERLAY_KEY_MISMATCH
        );
        let layer = |b: &[u8], ov| validate_for_layer("s-7-1-0-0-0", b, ov);
        assert_eq!(layer(&o, true), Ok(()));
        assert_eq!(layer(&s, false), Ok(()));
        assert_eq!(
            layer(&s, true).unwrap_err().code,
            codes::OVERLAY_LAYER_REFUSED
        );
        assert_eq!(
            layer(&o, false).unwrap_err().code,
            codes::OVERLAY_NOT_OVERLAY_LAYER
        );
        assert_eq!(
            layer(b"xx", true).unwrap_err().code,
            codes::OVERLAY_TOO_SHORT
        );
    }

    #[test]
    fn overlay_layers_emit_only_empty_sections() {
        let empty = matter_bytes();
        assert_eq!(validate_for_layer("7-3-1-2-5", &empty, true), Ok(()));
        assert_eq!(
            validate_for_layer("registry", &registry::encode(&Registry::empty()), true),
            Ok(())
        );
        let rec = frame_record::encode(&frame_record::FrameRecord::empty(3));
        assert_eq!(validate_for_layer("frame-3", &rec, true), Ok(()));
        assert_eq!(
            validate_for_layer("frame-43", &rec, true).unwrap_err().code,
            codes::FRAME_RECORD_ID_MISMATCH
        );
        assert_eq!(
            validate_for_layer("bad", &rec, true).unwrap_err().code,
            codes::KEY_MALFORMED
        );
    }

    #[test]
    fn layer_kinds() {
        use crate::key::SurfaceKey;
        use LayerKind::{Overlay, Plain, Sheet};
        let k = SurfaceKey::new(7, 1, 0, 0, 0).unwrap();
        let key = "s-7-1-0-0-0";
        let sh = sheet::encode_empty(&k);
        let o = overlay::encode_empty(&k);
        let s = surface::encode_empty(&k);
        let kind = |b: &[u8], kind| validate_for_kind(key, b, kind).map_err(|e| e.code);
        assert_eq!(validate(key, &sh), Ok(()));
        assert_eq!(kind(&sh, Sheet), Ok(()));
        assert_eq!(kind(&sh, Plain), Err(codes::SHEET_NOT_SHEET_LAYER));
        assert_eq!(kind(&sh, Overlay), Err(codes::SHEET_NOT_SHEET_LAYER));
        assert_eq!(kind(&s, Sheet), Err(codes::SHEET_LAYER_REFUSED));
        assert_eq!(kind(&o, Sheet), Err(codes::SHEET_LAYER_REFUSED));
        assert_eq!(kind(b"xx", Sheet), Err(codes::SHEET_TOO_SHORT));
        assert_eq!(kind(&s, Plain), Ok(()));
        assert_eq!(kind(&o, Overlay), Ok(()));
        assert_eq!(kind(&o, Plain), Err(codes::OVERLAY_NOT_OVERLAY_LAYER));
        assert_eq!(kind(&s, Overlay), Err(codes::OVERLAY_LAYER_REFUSED));
        for g in [gas::encode_empty(&k), gas::encode_empty_ends(&k)] {
            assert_eq!(validate(key, &g), Ok(()));
            assert_eq!(kind(&g, Sheet), Ok(()));
            assert_eq!(kind(&g, Plain), Err(codes::GAS_NOT_SHEET_LAYER));
            assert_eq!(kind(&g, Overlay), Err(codes::GAS_NOT_SHEET_LAYER));
        }
        let mut bad = gas::encode_empty(&k);
        bad[4] = 2;
        assert_eq!(kind(&bad, Sheet), Err(codes::GAS_BAD_VERSION));
        assert_eq!(
            validate(key, &bad).unwrap_err().code,
            codes::GAS_BAD_VERSION
        );
        let empty = matter_bytes();
        assert_eq!(validate_for_kind("7-3-1-2-5", &empty, Sheet), Ok(()));
        assert_eq!(
            validate_for_kind("registry", &registry::encode(&Registry::empty()), Sheet),
            Ok(())
        );
        let rec = frame_record::encode(&frame_record::FrameRecord::empty(3));
        assert_eq!(validate_for_kind("frame-3", &rec, Sheet), Ok(()));
        for n in 0..3 {
            assert!(LayerKind::from_number(n).is_ok());
        }
        for n in [-1, 3, 255] {
            assert_eq!(
                LayerKind::from_number(n).unwrap_err().code,
                codes::LAYER_KIND_UNKNOWN
            );
        }
    }

    #[test]
    fn bad_keys_are_2xx() {
        for k in [
            "",
            "Registry",
            "1-2-3",
            "1-32-0-0-0",
            "1-1-2-0-0",
            "01-0-0-0-0",
        ] {
            let e = validate(k, &matter_bytes()).unwrap_err();
            assert_eq!(e.code, codes::KEY_MALFORMED, "{k:?}");
            assert!(e.reason.starts_with("key: "), "{}", e.reason);
        }
    }
}
