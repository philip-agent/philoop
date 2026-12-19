#!/bin/bash
# Build a native development bundle in a new directory. No Apple account required.
set -euo pipefail
[[ $(uname -s) == Darwin ]] || { echo "Run on macOS." >&2; exit 1; }
[[ $# == 1 ]] || { echo "Usage: bash tools/package-macos.sh NEW_DIRECTORY" >&2; exit 1; }
arch=$(uname -m)
case "$arch" in
    x86_64|arm64) ;;
    *) echo "Unexpected Mac architecture $arch" >&2; exit 1 ;;
esac
export MACOSX_DEPLOYMENT_TARGET=15.0
mkdir -p "$(dirname "$1")"
mkdir "$1"
out=$(cd "$1" && pwd -P)
cd "$(dirname "$0")/.."
scratch=$(mktemp -d "$out/.stage.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
bundle="$out/Philoop.app"
bin="$bundle/Contents/MacOS"
helpers="$bundle/Contents/Helpers"
resources="$bundle/Contents/Resources"
mkdir -p "$bin" "$helpers" "$resources"

# Ask Cargo for its actual outputs, including when CARGO_TARGET_DIR is set.
version=$(cargo metadata --no-deps --locked --format-version 1 |
    jq -er '.packages[] | select(.name=="philoop") | .version')
cargo build --workspace --locked --release --bins --message-format=json-render-diagnostics > "$scratch/build.jsonl"
# The desktop runs alone in MacOS. Every other program is a helper.
for tool in philoop philoop-agent philoop-output philoop-python philoop-render philoop-score; do
    source=$(jq -ers --arg tool "$tool" '.[] | select(.reason=="compiler-artifact" and
        .target.name==$tool and .target.kind==["bin"] and .executable) | .executable' "$scratch/build.jsonl")
    [[ $(lipo -archs "$source") == "$arch" ]]
    if [[ $tool == philoop ]]; then dest="$bin/$tool"; else dest="$helpers/$tool"; fi
    install -m 755 "$source" "$dest"
    cmp "$source" "$dest"
done

# Ship the same editable instruments, project guides and licenses as on Windows.
git ls-files -- README.md AGENTS.md PHILOSOPHY.md LICENSE-APACHE LICENSE-MIT \
    docs/editor.md docs/agent-api.md docs/testing.md \
    {audio,music}/{AGENTS.md,README.md,LICENSE-APACHE,LICENSE-MIT} \
    'audio/docs/*.md' 'music/docs/*.md' \
    app/src/templates/{bloom,cross,dusk,lift,rush}.json app/src/templates/{flare,veil}.py > "$scratch/resources"
while IFS= read -r file; do
    mkdir -p "$resources/$(dirname "$file")"
    install -m 644 "$file" "$resources/$file"
    cmp "$file" "$resources/$file"
done < "$scratch/resources"

cargo run -p philoop --locked --release --example macos_icon -- "$scratch/Philoop.iconset"
iconutil -c icns "$scratch/Philoop.iconset" -o "$resources/Philoop.icns"
plist="$bundle/Contents/Info.plist"
cat > "$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.philip-roy-jones.philoop</string>
    <key>CFBundleName</key><string>Philoop</string>
    <key>CFBundleExecutable</key><string>philoop</string>
    <key>CFBundleIconFile</key><string>Philoop.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Philoop uses audio input when you choose to record.</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Philoop Song</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>CFBundleTypeIconFile</key><string>Philoop.icns</string>
            <key>LSHandlerRank</key><string>Owner</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>io.github.philip-roy-jones.philoop.song</string>
            </array>
        </dict>
    </array>
    <key>UTExportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key><string>io.github.philip-roy-jones.philoop.song</string>
            <key>UTTypeDescription</key><string>Philoop Song</string>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.data</string>
            </array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>phlp</string>
                </array>
            </dict>
        </dict>
    </array>
</dict>
</plist>
PLIST
plutil -lint "$plist"
# Nested code must be signed before the enclosing bundle.
for helper in "$helpers"/philoop-*; do
    codesign --force --sign - "$helper"
done
codesign --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"

# Rehearse the actual ZIP after relocation, away from the checkout and build.
archive="$scratch/Philoop-macOS-$arch.zip"
ditto -c -k --keepParent "$bundle" "$archive"
unpacked="$scratch/Moved Application"
ditto -x -k "$archive" "$unpacked"
copy="$unpacked/Philoop.app"
diff -qr "$bundle" "$copy"
codesign --verify --deep --strict "$copy"
export PHILOOP_PACKAGE="$copy"
helpers_copy="$copy/Contents/Helpers"
export PHILOOP_PYTHON_COMPILER="$helpers_copy/philoop-python"
(
    cd "$scratch"
    export PHILOOP_HOME="$scratch/Test Songs"
    "$helpers_copy/philoop-score" describe > /dev/null
    "$helpers_copy/philoop-render" describe --section transport |
        jq -e '.device_support == true and .binary_present == true and
            (.commands | contains(["play", "rehearse"]))' > /dev/null
    if message=$("$helpers_copy/philoop-output" philoop-output-v1 2>&1); then exit 1; fi
    [[ $message == "missing device mapping" ]]
    "$copy/Contents/MacOS/philoop" --check-desktop --demo --play |
        jq -e '.silent_open and .silent_stop and .peak > 0.1 and .captured_frames == 768000 and
            all(.helpers[]; .)'
)
cargo test -p philoop --release --locked --test native -- --include-ignored \
    --skip native_proof_standalone --skip six_language_project
codesign --verify --deep --strict "$copy"
mv "$archive" "$out/"
shasum -a 256 "$out/Philoop-macOS-$arch.zip"
