# Validation error codes

Every validation failure carries one stable numeric code and a human-readable reason. Callers compare codes; reasons are for people and may be reworded. A code never changes meaning once published. A new rule gets a new code, and a retired rule's code is never reused.

The codes are defined in `crates/gx-core/src/error.rs` (module `codes`). This table is the reference.

## Ranges

| Range | Group | Status |
|---|---|---|
| 100 to 199 | Header: length, magic, version, flags, reserved fields | in use |
| 200 to 299 | Key: header fields must match the chunk key | in use |
| 300 to 399 | Geometry: cell edge and origin | in use |
| 400 to 499 | Sample block: resolution, lengths, empty section rules, zstd framing | in use |
| 500 to 599 | Channel values, including the vacuum rules | in use |
| 600 to 649 | Frame registry, one registry (`matter-format.md` sections 5.1 to 5.3) | in use |
| 650 to 699 | Frame registry, union of a build's registries (`matter-format.md` section 5.2) | in use |
| 700 to 799 | Hub container (`matter-format.md` section 6) | in use |
| 800 to 899 | Compositing (`matter-format.md` section 3.5), not byte rules | in use |
| 900 to 929 | Source manifest (`client-compute.md` section 5.1) | in use |
| 930 to 959 | Module request bytes, tile bytes, and the source id list (`client-compute.md` section 4) | in use |
| 960 to 979 | Section addresses and span indices (`client-compute.md` sections 2.4 and 3) | in use |
| 1000 to 1019 | Epoch indexes and the epoch rule (`client-compute.md` section 5.4) | in use |
| 1091 to 1109 | Gas tiles and the layer kinds (`matter-format.md` section 14.7) | in use |

## Check order

`decode` and `validate` run `matter-format.md` section 4 steps 1, 2, and 4 through 8 in that order and stop at the first failing rule. Step 3, the registry branch, belongs to the top-level validator that dispatches on the key. Within each step the checks run in the order of the table below. For channel values (step 8):

1. Each channel's own rule, channel by channel in wire order (density, state, temperature, albedo, roughness, attenuation, radiating temperature, occupancy). Within a channel, samples run in index order, and for each sample the finiteness rule comes before the range rule. Albedo checks bands 0, 1, 2 of a sample before moving to the next sample.
2. Then the vacuum and occupancy rules, sample by sample in index order. For a sample with a non-zero density: the vacuum state (522), then occupancy 0 (529). For a sample with density 0: a non-vacuum state (521), then the zero rules for temperature, albedo bands 0 to 2, roughness, attenuation, radiating temperature, and occupancy (523 to 528).

A reason names the sample and the channel, `sample INDEX channel NAME: PROBLEM`, with the band for albedo (`albedo[1]`). The validator builds no text while checks pass; the reason is formatted only for the rule that failed.

A value of negative zero compares equal to zero, so it passes "greater than or equal to 0", counts as density 0, and as an occupancy counts as 0 (so it fails 529 on a matter sample).

Step 1 checks the version after the magic: a `format_version` of 1 or 2 fails with 107 (retired, `matter-format.md` section 9), any other value but 3 with 103.

### Frame registry

`registry::decode` and `registry::validate` check one registry in this order and stop at the first failing rule:

1. Length at least 24 (601), magic (602), version (610 for the retired version 1, 603 for any version other than 2), reserved `u16` at offset 6 (604), reserved `u32` at offset 20 (605), finite epoch (606), length exactly `24 + 184 * frame_count` (607), epoch 0, the origin (609).
2. Then record by record in file order. For each record: its `frame_id` against the previous record's (612 if lower, 613 if equal), the reserved bytes (611), then the field rules in table order, 614 to 633.

`Registry::new` runs the same rules on frames it has sorted by id: epoch (606), the frame count (608), epoch 0 (609), then for each frame in id order a repeated id (613) and the field rules 614 to 633. `Registry::empty()` is the empty registry with epoch 0 and cannot fail.

The oblateness and moment rules (626 to 633) run after the root rules, in this order: `j2` finite (626) and not negative (627); `reference_radius` finite (628), greater than 0 when `j2` is above 0 (629), and 0 when `j2` is 0 (630); `principal_moments` finite (631), all 0 or all greater than 0 (632), and each no greater than the sum of the other two (633). Equality in the last rule is allowed.

### Hub container

`container::decode_chunk` and `container::decode_registry_chunk` read the whole table before any section, in this order, and stop at the first failing rule:

1. At least 4 bytes (701), then `section_count` not negative (702).
2. Entry by entry in table order, field by field: id length (703 if cut off, 704 if negative), id bytes (703 if cut off, 705 if not UTF-8), `codec_len` (703 if cut off, 706 if negative, 707 if above 0), `data_offset` (703, 708), `data_len` (703, 709).
3. Then entry by entry against the data region that follows the table: an entry starting before the previous entry's end (710) or after it (711; the first entry must start at 0), an entry ending past the data region (712). After the last entry, any bytes left in the data region (713).
4. Then each section in table order, with `matter::decode` against the key, or `registry::decode`. A failing section keeps its own code (101 to 529, or 601 to 633), and its reason starts with `section INDEX:`.

A container with `section_count` 0 and no data is valid and holds no sections. Layer ids are read only to move past them. They are never returned and never appear in a reason.

### Top-level validator

`validate(key, bytes)` and `gx_validate` parse the key first (206). The key `registry` selects the registry rules; any cell key selects the matter rules. Through the C ABI, null pointer checks come first: `key` (207), then the key's UTF-8 (206), then `bytes` (106).

`FrameTree::from_registries` checks the union in this order: ids unique across registries (652), the number of roots (653, 654), every parent present (655), no cycle (656).

Negative zero counts as zero for the root position and velocity rules, for `j2`, `reference_radius`, and `principal_moments`, and for the epoch (609). Every registry's epoch is 0, so the union does not compare epochs.

### Source manifest

`manifest::decode`, `manifest::validate`, and `gx_manifest_validate` check, in order: length at least 12 (901), magic (902), version (903), reserved `u16` at offset 6 (904), length exactly `12 + 48 * entry_count` (905), then entry by entry: its `id` against the previous entry's (906 if lower, 907 if equal). `Manifest::new` sorts, then checks the entry count (908) and repeated ids (907). Through the C ABI a null `bytes` with a non-zero length returns 106 first.

### Epoch index

`epochs::decode`, `epochs::validate`, and `gx_epochs_validate` check, in order: length at least 20 (1001), magic (1002), version (1003), reserved `u16` at offset 6 (1004), `epoch seconds` greater than 0 (1005), length exactly `20 + 40 * entry_count` (1006), then entry by entry: its epoch index greater than the previous entry's (1007, for a lower or an equal one). `EpochIndex::new` checks `epoch seconds` (1005), sorts, then checks the entry count (1008) and repeated epoch indexes (1007). Through the C ABI a null `bytes` with a non-zero length returns 106 first.

`epochs::check_layer`, `epochs::manifest_for_span`, and `gx_epochs_manifest` then check `span_seconds` greater than 0 (1009) and `epoch seconds` a whole multiple of `span_seconds` (1010). `gx_epochs_manifest` checks a null `out32` (1011) before anything else and returns every code negated.

### Module request, tiles, and source ids

`module_io::decode_request` checks, in order: length at least 36 (931), magic (932), version (933), reserved `u16` at offset 6 (934), length exactly `36 + key_len` (935), and a key that is UTF-8 and a chunk key (936).

`module_io::decode_tiles` checks length at least 4 (941), then tile by tile: 12 bytes of id and length present and the announced bytes present (942), the id greater than the previous one (944), and finally no bytes after the last tile (943). `module_io::encode_tiles` reports 944 for ids out of order and 945 for a count or a tile length that does not fit a `u32`.

`module_io::decode_source_ids` checks the length is a multiple of 8 (951), then each id greater than the previous one (952). `encode_source_ids` reports 952.

### Section addresses

`address::span_index` fails with 961 for a time before the origin, checked before the span length. `gx_section_address` checks, in order: `out32` null (962), `module32` null (962), `key` null with a non-zero length (207), then the key's UTF-8 and syntax (206). `section_address` in Rust cannot fail.

## Codes

### 100 to 199: header (section 4 steps 1 and 2, section 3.2)

| Code | Rule |
|---|---|
| 101 | The input is shorter than the 72-byte header. |
| 102 | The magic is not `0x33 0x47 0x4D 0x53`. |
| 103 | `format_version` is not 3 and not a retired version (1 or 2, code 107). |
| 104 | A `flags` bit other than bit 0 (EMPTY) and bit 1 (ZSTD) is set. |
| 105 | The reserved `u16` at offset 18 is not 0. |
| 106 | The C ABI was given a null `bytes` pointer with a non-zero `bytes_len`. No byte vector. |
| 107 | `format_version` is 1 or 2, retired with format version 3 (section 9): version 2 has no occupancy channel and version 1 no radiating temperature. |

### 200 to 299: key (section 4 step 4, section 2)

| Code | Rule |
|---|---|
| 200 | The cell key passed to the validator is not valid (depth above 31 or a coordinate not below `2^depth`). Reachable only through the Rust API: a key string that parses is always valid. No byte vector. |
| 201 | Header `frame_id` differs from the key. |
| 202 | Header `depth` differs from the key. |
| 203 | Header `cell_x` differs from the key. |
| 204 | Header `cell_y` differs from the key. |
| 205 | Header `cell_z` differs from the key. |
| 206 | The key string given to the top-level validator does not parse as a chunk key (section 2), or through the C ABI its bytes are not UTF-8. |
| 207 | The C ABI was given a null `key` pointer with a non-zero `key_len`. No byte vector. |
| 208 | A cell key was required and `registry` was given. Reachable only through `container::chunk_mass` and the WebAssembly `decode_chunk_mass`. No byte vector. |

### 300 to 399: geometry (section 4 step 5, section 3.2)

| Code | Rule |
|---|---|
| 301 | `cell_edge` is NaN or infinite. |
| 302 | `cell_edge` is zero or negative. |
| 303 | A component of `cell_origin` is NaN or infinite (checked x, y, z). |

### 400 to 499: sample block (section 4 steps 6 and 7, sections 3.3 and 3.4)

| Code | Rule |
|---|---|
| 401 | EMPTY is set and `resolution` is not 0. |
| 402 | EMPTY is set and `sample_block_len` is not 0. |
| 403 | EMPTY and ZSTD are both set. |
| 404 | EMPTY is set and bytes follow the header. |
| 411 | EMPTY is clear and `resolution` is not 1 to 64. |
| 412 | `sample_block_len` is not `resolution^3 * 29`. |
| 413 | ZSTD is clear and the bytes after the header are not exactly `sample_block_len` long. |
| 414 | ZSTD is set and the bytes after the header do not start with a readable zstd frame, or the frame fails to decompress. |
| 415 | ZSTD is set and bytes follow the first zstd frame. |
| 416 | ZSTD is set and the frame decompresses to a length other than `sample_block_len`. |
| 417 | The sample arrays given to `Section::new` do not hold `resolution^3` samples. Reachable only through the Rust API. No byte vector. |

### 500 to 599: channel values (section 4 step 8, section 3.3)

| Code | Rule |
|---|---|
| 501 | A density is NaN or infinite. |
| 502 | A density is negative. |
| 503 | A state byte is above 4. |
| 504 | A temperature is NaN or infinite. |
| 505 | A temperature is negative. |
| 506 | An albedo band is NaN or infinite. |
| 507 | An albedo band is below 0 or above 1. |
| 508 | A roughness is NaN or infinite. |
| 509 | A roughness is below 0 or above 1. |
| 510 | An attenuation is NaN or infinite. |
| 511 | An attenuation is negative. |
| 512 | A radiating temperature is NaN or infinite. |
| 513 | A radiating temperature is negative. |
| 514 | An occupancy is NaN or infinite. |
| 515 | An occupancy is below 0 or above 1. |
| 521 | A sample with density 0 has a state other than vacuum. |
| 522 | A sample with density above 0 has the vacuum state. |
| 523 | A vacuum sample has a temperature other than 0. |
| 524 | A vacuum sample has an albedo band other than 0. |
| 525 | A vacuum sample has a roughness other than 0. |
| 526 | A vacuum sample has an attenuation other than 0. |
| 527 | A vacuum sample has a radiating temperature other than 0. |
| 528 | A vacuum sample has an occupancy other than 0. |
| 529 | A sample with density above 0 has occupancy 0. |

### 600 to 649: one frame registry (sections 5.1, 5.2, and 5.3)

Returned by `registry::decode`, `registry::validate`, and `Registry::new`.

| Code | Rule |
|---|---|
| 601 | The input is shorter than the 24-byte registry header. |
| 602 | The magic is not `0x33 0x47 0x52 0x47`. |
| 603 | `format_version` is neither 2 nor the retired 1. |
| 604 | The reserved `u16` at offset 6 is not 0. |
| 605 | The reserved `u32` at offset 20 is not 0. |
| 606 | `epoch` is NaN or infinite. |
| 607 | The input length is not exactly `24 + 184 * frame_count`. |
| 608 | More frames than a `u32` counts were given to `Registry::new`. Reachable only through the Rust API. No byte vector. |
| 609 | `epoch` is not 0: the epoch must be 0, the origin (section 5). |
| 610 | `format_version` is 1: registry format version 1, with 144-byte records, is retired (section 9). |
| 611 | A record's 7 reserved bytes at offset 25 are not all 0. |
| 612 | A record's `frame_id` is lower than the previous record's. Records must already be ascending; the decoder never sorts. |
| 613 | Two records in one registry have the same `frame_id`. |
| 614 | `root_extent` is NaN or infinite. |
| 615 | `root_extent` is zero or negative. |
| 616 | `max_depth` is above 31. |
| 617 | `mass` is NaN or infinite. |
| 618 | `mass` is negative. |
| 619 | A component of `position` is NaN or infinite. |
| 620 | A component of `velocity` is NaN or infinite. |
| 621 | A component of `orientation` is NaN or infinite. |
| 622 | `orientation` is not a unit quaternion: its norm differs from 1 by more than `1e-9`. |
| 623 | A component of `angular_velocity` is NaN or infinite. |
| 624 | A root frame (`parent_frame_id` is `0xFFFFFFFFFFFFFFFF`) has a `position` other than 0. |
| 625 | A root frame has a `velocity` other than 0. |
| 626 | `j2` is NaN or infinite. |
| 627 | `j2` is negative. |
| 628 | `reference_radius` is NaN or infinite. |
| 629 | `j2` is above 0 and `reference_radius` is not greater than 0. |
| 630 | `j2` is 0 and `reference_radius` is not 0. |
| 631 | A component of `principal_moments` is NaN or infinite. |
| 632 | `principal_moments` are neither all 0 nor all greater than 0. |
| 633 | One of the `principal_moments` is greater than the sum of the other two. |

### 650 to 699: union of a build's registries (section 5.2)

Returned by `FrameTree::from_registries`. These rules span several registries, so the per-section validator never reports them; the renderer does.

| Code | Rule |
|---|---|
| 651 | Retired: two registries that declared frames had different `epoch` values. Every registry's epoch is now 0 (609), so nothing returns this code. |
| 652 | A `frame_id` is declared by more than one registry. |
| 653 | The union has no root frame. This includes a union with no frames at all. |
| 654 | The union has more than one root frame. |
| 655 | A frame's `parent_frame_id` is not a frame in the union. |
| 656 | Following parents from some frame never reaches the root: a cycle, including a frame that is its own parent. |

### 700 to 799: hub container (section 6)

Returned by `container::decode_chunk` and `container::decode_registry_chunk`. Every integer in the container is a little-endian `i32`.

| Code | Rule |
|---|---|
| 701 | The input is shorter than the 4-byte `section_count`. |
| 702 | `section_count` is negative. |
| 703 | The table ends inside an entry: a field, or the id or codec bytes it announces, runs past the end of the input. |
| 704 | An entry's id length is negative. |
| 705 | An entry's id bytes are not UTF-8. |
| 706 | An entry's `codec_len` is negative. |
| 707 | An entry's `codec_len` is above 0. No codec is defined, so the bytes cannot be read. |
| 708 | An entry's `data_offset` is negative. |
| 709 | An entry's `data_len` is negative. |
| 710 | An entry starts before the end of the previous entry: entries overlap or are out of order. |
| 711 | An entry starts after the end of the previous entry (or the first entry after 0), leaving bytes no entry owns. |
| 712 | An entry ends past the end of the data region. |
| 713 | Bytes follow the end of the last entry in the data region. |

### 800 to 899: compositing (section 3.5)

Returned by `composite`. These are not byte rules and have no vectors.

| Code | Rule |
|---|---|
| 801 | No sections were given. |
| 802 | The sections do not all have the same key. |
| 803 | The sections do not all have the same origin. |
| 804 | The sections do not all have the same edge. |

A composite whose summed density overflows `f32` fails with 501, because the result is checked like any other section.

### 900 to 929: source manifest (`client-compute.md` section 5.1)

| Code | Rule |
|---|---|
| 901 | The input is shorter than the 12-byte manifest header. |
| 902 | The magic is not `3GXM` (`0x33 0x47 0x58 0x4D`). |
| 903 | `version` is not 1. |
| 904 | The reserved `u16` at offset 6 is not 0. |
| 905 | The input length is not exactly `12 + 48 * entry_count`. |
| 906 | An entry's `id` is lower than the previous entry's. |
| 907 | Two entries have the same `id`. |
| 908 | More entries than a `u32` counts were given to `Manifest::new`. Reachable only through the Rust API. No byte vector. |

### 930 to 959: module request, tiles, and source ids (`client-compute.md` section 4)

| Code | Rule |
|---|---|
| 931 | The input is shorter than the 36-byte request header. |
| 932 | The magic is not `3GXQ` (`0x33 0x47 0x58 0x51`). |
| 933 | The request `version` is not 1. |
| 934 | The reserved `u16` at offset 6 is not 0. |
| 935 | The input length is not exactly `36 + key_len`. |
| 936 | The key is not UTF-8 or not a chunk key. |
| 941 | The tile bytes are shorter than the 4-byte count. |
| 942 | A tile's id, length, or bytes run past the end of the input. |
| 943 | Bytes follow the last tile. |
| 944 | A tile's id is not greater than the previous tile's. |
| 945 | More tiles than a `u32` counts, or a tile longer than a `u32` length, were given to `encode_tiles`. Reachable only through the Rust API. No byte vector. |
| 951 | A source id list's length is not a multiple of 8. |
| 952 | A source id is not greater than the previous one. |

### 960 to 979: section addresses and span indices (`client-compute.md` sections 2.4 and 3)

| Code | Rule |
|---|---|
| 961 | A span index was asked for a time before the origin. |
| 962 | The C ABI was given a null `module32` or `out32`, or the WebAssembly export a module or manifest hash that is not 32 bytes. |

### 1000 to 1019: epoch indexes and the epoch rule (`client-compute.md` section 5.4)

| Code | Rule |
|---|---|
| 1001 | The input is shorter than the 20-byte epoch index header. |
| 1002 | The magic is not `3GXE` (`0x33 0x47 0x58 0x45`). |
| 1003 | `version` is not 1. |
| 1004 | The reserved `u16` at offset 6 is not 0. |
| 1005 | `epoch seconds` is 0. |
| 1006 | The input length is not exactly `20 + 40 * entry_count`. |
| 1007 | An entry's epoch index is not greater than the previous entry's: entries are not strictly ascending. |
| 1008 | More entries than a `u32` counts were given to `EpochIndex::new`. Reachable only through the Rust API. No byte vector. |
| 1009 | The epoch rule was asked for a layer with `span_seconds` 0. |
| 1010 | `epoch seconds` is not a whole multiple of the layer's `span_seconds`. |
| 1011 | `gx_epochs_manifest` was given a null `out32`. |

## Frame records (`matter-format.md` section 11.3)

Checked by `frame_record::validate` (and `gx_validate` under a `frame-{frameId}` key) in this order. `frame_record::decode` runs the same checks without 1026.

| Code | Rule |
|---|---|
| 1021 | The record is not exactly 88 bytes. |
| 1022 | The magic is not `3GFR` (`0x33 0x47 0x46 0x52`). |
| 1023 | `format_version` is not 1. |
| 1024 | A `flags` bit other than bit 0 (EMPTY) is set. |
| 1025 | A reserved byte at offsets 33 to 39 is not 0. |
| 1026 | `frame_id` differs from the key. |
| 1027 | EMPTY is set and a byte after `frame_id` is not 0 (so `-0.0` is refused). |
| 1028 | `root_extent` is not finite and greater than 0, `max_depth` is above 31, or `mass` is not finite and at least 0 (section 5.2). |
| 1029 | `j2` is not finite and at least 0, `reference_radius` is not finite, not greater than 0 while `j2` is, or not 0 while `j2` is 0, or `principal_moments` are not finite, not all 0 or all greater than 0, or one is greater than the sum of the other two (section 5.2). |

## Input lists and input bytes (`client-compute.md` section 4.1)

Checked by `module_io::decode_input_list` (1031 to 1036, in this order, entry by entry) and `module_io::decode_inputs` (1037, 1038). Whether a slot is a layer slot of the config is the host's check.

| Code | Rule |
|---|---|
| 1031 | Fewer than 4 bytes, so the input list has no count. |
| 1032 | More than 64 entries. |
| 1033 | An entry's slot, key length, or key runs past the end. |
| 1034 | Bytes follow the last entry. |
| 1035 | A key is not UTF-8 or not a chunk key. |
| 1036 | An entry is not after the previous one by slot, then key bytes (unsorted or duplicate). |
| 1037 | Input bytes: fewer than 4 bytes, an input runs past the end, or (encoding) an input too long for a `u32` length. |
| 1038 | Input bytes: bytes follow the last input. |
| 1039 | C ABI: a null pointer with a non-zero length, a null output pointer, an entry index past the end, or a key buffer too small. |

## Identities and address version 2 (`client-compute.md` sections 3, 10.3, 10.5)

Checked by `address`.

| Code | Rule |
|---|---|
| 1041 | A version 2 address was asked for with no slots; a layer without inputs uses version 1. |
| 1042 | A slot kind byte is neither 0 (layer slot) nor 1 (frames slot). |
| 1043 | Slot bytes are not a multiple of 33, record hash bytes not a multiple of 32, or more slots than a `u32` counts. |
| 1044 | The input span index does not fit a `u64`. |
| 1045 | C ABI: a null hash or output pointer, or a null slots or hashes pointer with a non-zero length. |

## Overlay tiles and the layer-aware check (`matter-format.md` section 12.5, `client-compute.md` section 2.2)

Checked by `overlay` in this order, then by `validate::validate_for_layer`. Under a surface key, `gx_validate` checks bytes that begin with `3GSO` as an overlay tile and any other bytes as a surface tile (980 to 990).

| Code | Rule |
|---|---|
| 1051 | Fewer than the 32 header bytes. |
| 1052 | The magic is not `3GSO`. |
| 1053 | `format_version` is not 1, 2, or 3. |
| 1054 | A reserved field is set, or a flag bit other than EMPTY, ZSTD, and ENDS in version 1, or other than EMPTY, ZSTD, AGITATION, AGITATION_ONLY, and ENDS in versions 2 and 3. |
| 1055 | `frame_id`, `face`, `level`, `x`, or `y` differs from the key. |
| 1056 | An EMPTY tile has the ZSTD flag, a non-zero `block_len`, or bytes after the header. |
| 1057 | `block_len` is not the block length (5 x 65^2 + 5 x 33^2 bytes, and 5 x 65^2 more with AGITATION), the bytes after the header are not the block, or the zstd frame is malformed or does not hold exactly the block. |
| 1058 | Under an overlay layer: a surface tile (`3GSF`) under a surface key, or a valid matter section, registry, or frame record that is not empty. |
| 1059 | Under any other layer: an overlay tile under a surface key. |

## Overlay tiles version 2, agitation, and version 3, ENDS (`matter-format.md` sections 12.2, 12.4, and 12.5)

Checked by `overlay` after 1054 and before 1055, 1083 first. A version 3 tile follows every version 2 rule.

| Code | Rule |
|---|---|
| 1081 | A version 2 or 3 tile has AGITATION_ONLY without AGITATION. |
| 1082 | A version 2 or 3 tile has AGITATION with EMPTY. |
| 1083 | A tile has ENDS without EMPTY, or ENDS in version 1 or 2. |

## Sheet tiles and the layer kinds (`matter-format.md` section 13.6, `client-compute.md` section 2.2)

Checked by `sheet` in this order, then by `validate::validate_for_kind`. Under a surface key, `gx_validate` checks bytes that begin with `3GSH` as a sheet tile, bytes that begin with `3GSO` as an overlay tile, and any other bytes as a surface tile (980 to 990).

| Code | Rule |
|---|---|
| 1061 | Fewer than the 48 header bytes, or than the header and the `8 x rhythm_count` bytes of rhythm rates (checked after 1070). |
| 1062 | The magic is not `3GSH`. |
| 1063 | `format_version` is not 1, 2, or 3. |
| 1064 | A reserved field or a flag bit other than EMPTY, ZSTD, and ENDS is set. |
| 1065 | `frame_id`, `face`, `level`, `x`, or `y` differs from the key. |
| 1066 | An EMPTY tile has the ZSTD flag, a non-zero state, rhythm count, density, refractive index, or `block_len`, or bytes after the header. |
| 1067 | The state is neither 1 (solid) nor 2 (fluid). |
| 1068 | More than 16 rhythms. |
| 1069 | The density is not finite and positive. |
| 1070 | The refractive index is not finite and at least 1. |
| 1071 | A rhythm rate is not finite and positive, or a rate is not above the one before it (the rates are strictly ascending). |
| 1072 | `block_len` is not the block length for the version and the rhythm count (`sheet::block_len_v`: the albedo takes 3 x 65^2 bytes in versions 1 and 2 and 6 x 65^2 in version 3), the bytes after the rhythm rates are not the block, or the zstd frame is malformed or does not hold exactly the block. |
| 1073 | A top or a parent top is not finite. |
| 1074 | A radiating temperature is not finite and at least 0. |
| 1075 | A rhythm term or a parent rhythm term is not finite. |
| 1076 | Under a sheet layer: a surface tile (`3GSF`) or an overlay tile (`3GSO`) under a surface key, or a valid matter section, registry, or frame record that is not empty. |
| 1077 | Under a plain or an overlay layer: a sheet tile under a surface key. |
| 1078 | `gx_validate_kind` or `validate_kind` was given a layer kind other than 0 (plain), 1 (overlay), or 2 (sheet). |
| 1079 | A sheet tile has ENDS without EMPTY, or ENDS in version 1 (checked after 1064). |

## Gas tiles and the layer kinds (`matter-format.md` section 14.7, `client-compute.md` section 2.2)

Checked by `gas` in this order, then by `validate::validate_for_kind`. Under a surface key, `gx_validate` checks bytes that begin with `3GSG` as a gas tile. Under a sheet layer a surface key takes a sheet tile or a gas tile; a surface or overlay tile there still fails with 1076.

| Code | Rule |
|---|---|
| 1091 | Fewer than the 88 header bytes, or than the header and the `4 x height_count` bytes of heights (checked after 1102). |
| 1092 | The magic is not `3GSG` (reached only through `gas::validate`: the dispatch by magic sends other bytes elsewhere). |
| 1093 | `format_version` is not 1. |
| 1094 | A reserved field (byte 19, bytes 28 to 31, bytes 72 to 87) or a flag bit other than EMPTY, ZSTD, and ENDS is set. |
| 1095 | A gas tile has ENDS without EMPTY. |
| 1096 | `frame_id`, `face`, `level`, `x`, or `y` differs from the key. |
| 1097 | An EMPTY tile has the ZSTD flag, a field after `y` that is not 0 (height count, attenuation, albedo, forward, temperature, `block_len`), or bytes after the header. |
| 1098 | The height count is not 2 to 32. |
| 1099 | An attenuation is not finite and at least 0. |
| 1100 | An albedo is not in 0 to 1 (NaN fails). |
| 1101 | `forward` is not above -1 and below 1 (NaN fails). |
| 1102 | The temperature is not finite and at least 0. |
| 1103 | A height is not finite, or a height is not above the one before it. |
| 1104 | `block_len` is not `4 x height_count x 65^2`, the bytes after the heights are not the block, or the zstd frame is malformed or does not hold exactly the block. |
| 1105 | A density is not finite and at least 0. |
| 1106 | Under a plain or an overlay layer: a gas tile under a surface key. |

## Short names

Each code has a short name, the identifier of its constant in `error::codes`, such as `BAD_MAGIC` for 102. `error::code_name` returns it in Rust and `gx_error_name` through the C ABI.

## C ABI contract

Declared in `include/gx_core.h` (`matter-format.md` section 7, `client-compute.md` sections 3, 5.1, and 5.4):

- `uint32_t gx_format_version(void)` returns the matter section format version, 1. The registry format version is 2 (`registry::VERSION`).
- `int32_t gx_validate(key, key_len, bytes, bytes_len, err_buf, err_cap)` returns 0 on success and the code from this table on failure. `key` is UTF-8 and need not be NUL terminated.
- On failure the reason is written to `err_buf` as NUL-terminated UTF-8, truncated to at most `err_cap - 1` bytes plus the NUL. Truncation never splits a UTF-8 sequence, so the written prefix may be shorter than `err_cap - 1` bytes. A reason that fits is written whole. With `err_cap` 1 only the NUL is written.
- With a null `err_buf` or a zero `err_cap`, nothing is written and the code is still returned. On success `err_buf` is never touched.
- A null pointer with length 0 is an empty input. A null `key` with a non-zero `key_len` returns 207 and a null `bytes` with a non-zero `bytes_len` returns 106: never undefined behavior.
- `int32_t gx_section_address(module32, manifest32_or_null, origin_utc_ms, span_seconds, span_index, key, key_len, out32)` writes the 32-byte section address of `client-compute.md` section 3 to `out32` and returns 0, or returns 962, 207, or 206 (see the check order above) and leaves `out32` untouched. A null `manifest32_or_null` means the layer has no source manifest.
- `int32_t gx_manifest_validate(bytes, len, err_buf, err_cap)` validates a source manifest, returning 0 or a code from 901 to 907 (106 for a null `bytes` with a non-zero `len`), and writes the reason to `err_buf` under the same rules as `gx_validate`.
- `int32_t gx_epochs_validate(bytes, len, err_buf, err_cap)` validates an epoch index, returning 0 or a code from 1001 to 1007 (106 for a null `bytes` with a non-zero `len`), and writes the reason to `err_buf` under the same rules as `gx_validate`.
- `int32_t gx_epochs_manifest(bytes, len, span_seconds, span_index, out32)` applies the epoch rule: epoch `floor(span_index * span_seconds / epoch_seconds)`, computed without overflow. It returns 0 and writes the epoch's 32-byte manifest hash to `out32`, or 1 when the index does not list the epoch (the section's address then takes 32 zero bytes). Otherwise it returns a code from this table negated (-1011, -106, -1001 to -1007, -1009, -1010, in the check order above) and leaves `out32` untouched; 1 and 0 are never codes, so the sign tells them apart.
- `int32_t gx_frame_record_agrees(registry, registry_len, record, record_len)` checks section 11.4: 0 when the registry declares the record's frame and the seven constant fields are bitwise equal, -1 when the registry does not declare the frame, -2 to -8 for the first differing field (`parent_frame_id`, `root_extent`, `max_depth`, `mass`, `j2`, `reference_radius`, `principal_moments`), or a code from this table negated: -106 for a null pointer with a non-zero length, -601 to -633 for an invalid registry (checked first), -1021 to -1029 for an invalid record (decoded without a key).
- `int32_t gx_layer_identity(module32, manifest32_or_null, origin_utc_ms, span_seconds, span_index, slots, slots_len, out32)` and `int32_t gx_section_address_v2(..., slots, slots_len, key, key_len, out32)` compute a layer identity (section 10.5) and a version 2 address (section 3). Slots are `count * 33` bytes: a kind byte (0 layer, 1 frames) and a 32-byte value. They return 0 or 1041 to 1045, and 206 or 207 for the key.
- `int32_t gx_frames_slot_value(hashes, hashes_len, out32)`, `int32_t gx_inputs_sha256(inputs, inputs_len, out32)`, and `int32_t gx_input_span_index(reader_span_index, reader_span_seconds, input_span_seconds, out)` compute a frames slot value, `X-Inputs-Sha256` over input bytes, and the input span index (section 10.3).
- `int32_t gx_input_list_validate(list, list_len, count_out_or_null, err_buf, err_cap)` validates an input list (1031 to 1036, 1039) and `int32_t gx_input_list_entry(list, list_len, index, slot_out, key_buf, key_cap, key_len_out)` reads one entry.
- `int32_t gx_validate_layer(key, key_len, bytes, len, overlay, err_buf, err_cap)` validates as `gx_validate` does for a layer that is an overlay layer when `overlay` is non-zero (section 12.5): under an overlay layer a surface key takes only an overlay tile, a cell key only the empty matter section, `registry` only the empty registry, and a frame key only the empty frame record (1058 otherwise); under any other layer an overlay tile fails with 1059. Return value, `err_buf`, and null pointer rules (106, 206, 207) as `gx_validate`.
- `int32_t gx_overlay_ends(bytes, len)`, `int32_t gx_sheet_ends(bytes, len)`, and `int32_t gx_gas_ends(bytes, len)` return 1 when `bytes` are an overlay tile (or a sheet tile, or a gas tile) carrying the ENDS flag (`matter-format.md` sections 12.4, 13.5, and 14.6), and 0 otherwise, also for a null `bytes`. They read the header alone and are meant for bytes that have been validated. The WebAssembly binding exports them as `overlay_ends(bytes)`, `sheet_ends(bytes)`, and `gas_ends(bytes)`, returning a boolean.
- `int32_t gx_validate_kind(key, key_len, bytes, len, kind, err_buf, err_cap)` validates for a layer of kind `kind`: 0 plain, 1 overlay, 2 sheet (sections 12.5, 13.6, and 14.7). Kinds 0 and 1 check as `gx_validate_layer` does with `overlay` 0 and 1 and also refuse a sheet tile (1077) and a gas tile (1106). Under a sheet layer a surface key takes only a sheet tile or a gas tile, a cell key only the empty matter section, `registry` only the empty registry, and a frame key only the empty frame record (1076 otherwise). Any other kind returns 1078, checked after the null pointer and key rules. Return value, `err_buf`, and null pointer rules (106, 206, 207) as `gx_validate`. The WebAssembly binding exports the same check as `validate_kind(key, bytes, kind)`.
- `const char* gx_error_name(int32_t code)` returns a static NUL-terminated short name, or the empty string for an unknown code (including 0). It never returns NULL and the string must not be freed.
- Every function is stateless and thread safe.

`tools/abi-check/abi_check.c` exercises this contract from C against the built shared library; `scripts/ci.sh` builds and runs it.

## Conformance vectors

`conformance/matter/invalid/` holds at least one file for every code above that bytes can trigger (every code from 101 to 529 except 106, 200, 206, 207, 208, and 417, which bytes alone cannot trigger). Files are named `CODE-RULE.bin`. `index.json` gives the key every file is validated under and maps each file name to its expected code.

`conformance/registry/invalid/` holds at least one file for every code from 601 to 633 except 608, named `CODE-RULE.bin`, with `index.json` mapping each file name to its expected code. `conformance/registry/union/` holds registries that are each valid alone, and its `index.json` lists cases: which files form the union, in order, and either the expected tree (root, frame count, every path to the root) or the expected code. There is at least one case for every code from 652 to 656.

`conformance/container/invalid/` holds one file for every code from 701 to 713, named `CODE-RULE.bin`, plus a container whose table is sound but whose first section fails with 102. `index.json` gives the key every file is decoded under and maps each file name to its code. `conformance/container/valid/` holds a matter chunk and a registry chunk with the expected decode results.

`conformance/manifest/invalid/` holds at least one file for every code from 901 to 907, and `conformance/manifest/valid/` holds valid manifests with their entries and hashes. `conformance/module-io/request/invalid/`, `tiles/invalid/`, and `sources/invalid/` hold at least one file for every code from 931 to 936, for 941 to 944, and for 951 and 952, each with an `index.json`, beside valid files with their decoded values. `conformance/address/spans.json` has a case for 961.

`conformance/frame-record/invalid/` holds at least one file for every code from 1021 to 1029, named `CODE-RULE.bin`; `index.json` gives the key every file is validated under (`frame-3`) and maps each file name to its code. `conformance/frame-record/valid/` holds a registry, valid records (a frame with moments, one with `j2`, the root, the empty record, and one whose mass differs from the registry), and `index.json` giving each record's key and its `gx_frame_record_agrees` result against the registry.

`conformance/overlay/invalid/` holds at least one file for every code from 1051 to 1057 and from 1081 to 1083, named `CODE-RULE.bin`, checked under an overlay layer (under `gx_validate` the bad magic file is a surface tile and fails with 981); `index.json` gives the key (`s-7-2-3-5-6`) and maps each file name to its code. `conformance/overlay/valid/` holds overlay tiles (uncompressed, compressed, empty, one of the example overlay module, version 2 tiles with agitation, with agitation only, and without agitation, a version 3 tile, and the empty tile of version 3 flagged ENDS) with `index.json` giving each key. `conformance/overlay/layer/` holds layer-aware cases for `gx_validate_layer`, each with its key, whether the layer is an overlay layer, and its code (0, 1058, or 1059). `conformance/module-overlay/` holds the example overlay module's cases.

`conformance/sheet/invalid/` holds at least one file for every code from 1061 to 1075 and for 1079, named `CODE-RULE.bin`, checked under a sheet layer; `index.json` gives the key (`s-7-2-3-5-6`) and maps each file name to its code. `conformance/sheet/valid/` holds sheet tiles with no rhythms, 2 rhythms, and 16 rhythms, each uncompressed and compressed, version 3 tiles (16 bit albedo values that are not multiples of 257) uncompressed and compressed, the empty tile, and the empty tiles flagged ENDS of versions 2 and 3, with `index.json` giving each key and rhythm count. `conformance/sheet/layer/` holds layer kind cases for `gx_validate_kind`, each with its key, its kind (0, 1, or 2), and its code (0, 1076, or 1077). `conformance/module-sheet/` and `conformance/module-sheet-solid/` hold the example sheet modules' cases, and `conformance/module-agitation/` the example agitation module's.

`conformance/gas/invalid/` holds at least one file for every code from 1091 to 1105, named `CODE-RULE.bin`, checked with `gas::validate` and, when it begins with `3GSG`, under a sheet layer and with `gx_validate` (the bad magic file is a sheet tile to the dispatch by magic); `index.json` gives the key (`s-5-3-2-1-2`) and maps each file name to its code. `conformance/gas/valid/` holds gas tiles with 2 heights, 32 heights, and 6 heights with a density of 0 at two of them, each uncompressed and compressed, the empty tile, and the empty tile flagged ENDS, with `index.json` giving each key and height count. `conformance/gas/layer/` holds layer kind cases for `gx_validate_kind` (codes 0 and 1106). `conformance/gas/eval/density.json` names one valid tile and lists points `(i, j, height)` with the density `gas::density_at` gives there, checked bit for bit natively and under Node (`gas_density_at`).

`conformance/input-list/invalid/` holds at least one file for every code from 1031 to 1036 with an `index.json`; `conformance/input-list/inputs.json` has cases for 1037 and 1038. `conformance/address-v2/cases.json` has a case for 1041 and an input span case for 1044.

`conformance/epochs/invalid/` holds at least one file for every code from 1001 to 1007, with an `index.json`. `conformance/epochs/valid/` holds valid epoch indexes with their entries and hashes and a table of epoch rule cases: `span_seconds` and `span_index` as decimal strings and the expected manifest hash, `null` for an epoch that is not listed, or the expected code (1009, 1010). The cases include span indexes on both sides of epoch boundaries and span indexes near the top of the `u64` range.
