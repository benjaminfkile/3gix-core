#!/bin/sh
# Full local CI: toolchain versions, format, lint, tests, conformance vector
# regeneration, WebAssembly build and export check, the WebAssembly build run
# under Node against the native conformance vectors, headless GPU compute
# probe, vocabulary lint (banned words and banned numbers) and its own test,
# native shared library builds (the core library and the module host), the C ABI check program, and the module determinism
# harness: the example modules (version 1, the frame module, the overlay
# module, version 2, the fluid and solid sheet modules, the agitation
# module, and the even and uneven gas modules)
# built for wasm32 and run natively through gx-module-host and under Node.
set -eu

cd "$(dirname "$0")/.."

step() {
    printf '\n==> %s\n' "$*"
}

step "1. toolchain versions"
rustc --version
cargo --version
wasm-pack --version
wasm-opt --version
node --version

step "2. cargo fmt"
cargo fmt --all -- --check

step "3. cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

step "4. cargo test"
cargo test --workspace

step "4b. conformance vectors regenerate byte for byte"
rm -rf target/conformance-check
cargo run -p conformance-gen --release -- target/conformance-check
diff -r target/conformance-check/matter conformance/matter
diff -r target/conformance-check/registry conformance/registry
diff -r target/conformance-check/container conformance/container
diff -r target/conformance-check/address conformance/address
diff -r target/conformance-check/address-v2 conformance/address-v2
diff -r target/conformance-check/input-list conformance/input-list
diff -r target/conformance-check/manifest conformance/manifest
diff -r target/conformance-check/epochs conformance/epochs
diff -r target/conformance-check/frame-record conformance/frame-record
diff -r target/conformance-check/module-io conformance/module-io
diff -r target/conformance-check/integrate conformance/integrate
diff -r target/conformance-check/light conformance/light
diff -r target/conformance-check/module conformance/module
diff -r target/conformance-check/module-v2 conformance/module-v2
diff -r target/conformance-check/module-frame conformance/module-frame
diff -r target/conformance-check/overlay conformance/overlay
diff -r target/conformance-check/module-overlay conformance/module-overlay
diff -r target/conformance-check/sheet conformance/sheet
diff -r target/conformance-check/gas conformance/gas
diff -r target/conformance-check/module-sheet conformance/module-sheet
diff -r target/conformance-check/module-sheet-solid conformance/module-sheet-solid
diff -r target/conformance-check/module-agitation conformance/module-agitation
diff -r target/conformance-check/module-gas conformance/module-gas
diff -r target/conformance-check/module-gas-uneven conformance/module-gas-uneven

step "5. cargo build wasm32"
cargo build -p gx-core --release --target wasm32-unknown-unknown

step "6. wasm-pack build"
wasm-pack build crates/gx-core --release --target web --out-dir ../../target/wasm-pkg

step "6b. wasm exports in the generated TypeScript declarations"
for f in format_version validate validate_layer validate_kind decode_chunk_mass section_address manifest_validate \
    epochs_validate epochs_manifest \
    overlay_ends sheet_ends gas_ends gas_density_at \
    layer_identity section_address_v2 frames_slot_value inputs_sha256 \
    input_span_index input_list_validate \
    universe_seconds wall_ms integrate_registry \
    light_retarded_state; do
    grep -q "export function $f(" target/wasm-pkg/gx_core.d.ts || {
        echo "missing wasm export: $f" >&2
        exit 1
    }
done
echo "wasm exports ok"

step "6c. wasm under Node matches the native conformance vectors"
node scripts/wasm-node-check.mjs

step "7. wasm-opt"
wasm-opt -O2 target/wasm-pkg/gx_core_bg.wasm -o target/wasm-pkg/gx_core_bg.opt.wasm

step "8. gpu-probe"
cargo run -p gpu-probe --release

step "9. vocab-lint, banned words and banned numbers"
sh scripts/vocab-lint.sh

step "9b. vocab-lint finds a banned number and honors only a measured reference in tests/"
sh scripts/vocab-lint-test.sh

step "10. native shared library"
cargo build -p gx-core --release
ls target/release/libgx_core.so

step "10b. module host shared library"
cargo build -p gx-module-host --release
ls -l target/release/libgx_module_host.so

step "11. C ABI check program"
mkdir -p target/abi-check
cc -std=c99 -Wall -Wextra -Werror -pedantic -Iinclude \
    tools/abi-check/abi_check.c -Ltarget/release -lgx_core \
    -o target/abi-check/abi_check
LD_LIBRARY_PATH=target/release target/abi-check/abi_check \
    conformance/registry/valid/tree.bin \
    conformance/matter/valid/res16-zstd.bin 11-5-17-3-30 \
    conformance/registry/invalid/610-version-1-registry.bin \
    conformance/manifest/valid/three.bin \
    conformance/manifest/invalid/906-not-sorted.bin \
    conformance/epochs/valid/regular.bin \
    conformance/epochs/invalid/1007-not-ascending.bin \
    conformance/frame-record/valid/registry.bin \
    conformance/frame-record/valid/j2.bin \
    conformance/frame-record/valid/disagrees-mass.bin \
    conformance/overlay/valid/zstd.bin \
    conformance/overlay/layer/surface-under-overlay.bin \
    conformance/sheet/valid/rhythms-2-zstd.bin \
    conformance/overlay/valid/ends.bin \
    conformance/sheet/valid/ends.bin \
    conformance/gas/valid/heights-2-zstd.bin \
    conformance/gas/valid/ends.bin

step "12. example modules for wasm32"
cargo build -p gx-module-test -p gx-module-frame -p gx-module-reader -p gx-module-overlay \
    -p gx-module-sheet -p gx-module-sheet-solid -p gx-module-agitation \
    -p gx-module-gas -p gx-module-gas-uneven \
    --release --target wasm32-unknown-unknown
module=target/wasm32-unknown-unknown/release/gx_module_test.wasm
ls -l "$module" target/wasm32-unknown-unknown/release/gx_module_frame.wasm \
    target/wasm32-unknown-unknown/release/gx_module_reader.wasm \
    target/wasm32-unknown-unknown/release/gx_module_overlay.wasm \
    target/wasm32-unknown-unknown/release/gx_module_sheet.wasm \
    target/wasm32-unknown-unknown/release/gx_module_sheet_solid.wasm \
    target/wasm32-unknown-unknown/release/gx_module_agitation.wasm \
    target/wasm32-unknown-unknown/release/gx_module_gas.wasm \
    target/wasm32-unknown-unknown/release/gx_module_gas_uneven.wasm
sha256sum target/wasm32-unknown-unknown/release/gx_module_reader.wasm \
    target/wasm32-unknown-unknown/release/gx_module_overlay.wasm \
    target/wasm32-unknown-unknown/release/gx_module_sheet.wasm \
    target/wasm32-unknown-unknown/release/gx_module_sheet_solid.wasm \
    target/wasm32-unknown-unknown/release/gx_module_agitation.wasm \
    target/wasm32-unknown-unknown/release/gx_module_gas.wasm \
    target/wasm32-unknown-unknown/release/gx_module_gas_uneven.wasm

step "13. module determinism harness, native and Node"
sh scripts/module-determinism.sh "$module" conformance/module
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_frame.wasm \
    conformance/module-frame
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_reader.wasm \
    conformance/module-v2
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_overlay.wasm \
    conformance/module-overlay
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_sheet.wasm \
    conformance/module-sheet
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_sheet_solid.wasm \
    conformance/module-sheet-solid
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_agitation.wasm \
    conformance/module-agitation
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_gas.wasm \
    conformance/module-gas
sh scripts/module-determinism.sh target/wasm32-unknown-unknown/release/gx_module_gas_uneven.wasm \
    conformance/module-gas-uneven

step "13b. the harness fails on a wrong expected hash"
rm -rf target/module-vectors-broken
cp -r conformance/module target/module-vectors-broken
echo 0000000000000000000000000000000000000000000000000000000000000000 \
    > target/module-vectors-broken/05-span.sha256
if sh scripts/module-determinism.sh "$module" target/module-vectors-broken > /dev/null 2>&1; then
    echo "module-determinism accepted a wrong hash" >&2
    exit 1
fi
echo "harness rejects a wrong hash"

printf '\nci ok\n'
