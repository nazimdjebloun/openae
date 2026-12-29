#!/bin/bash
# Builds openAE into build/openae, for this Linux machine.
#
#   ./build-linux.sh                    build the optimized build
#   ./build-linux.sh --debug            a quicker build, for trying something out
#   ./build-linux.sh --archive          also write build/openAE-linux-<arch>.tar.gz
#   ./build-linux.sh --install          also install the binary, app icon,
#                                       desktop entry and Chromium sandbox profile
#   ./build-linux.sh --desktop-shortcut with --install, also put a launcher on
#                                       the Desktop
#
# The app is not packaged yet: this only builds the binary so Linux support
# can be tested. It needs Rust 1.95 or newer and the system libraries GPUI
# uses. On Ubuntu/Debian:
#
#   sudo apt install -y build-essential clang cmake pkg-config libssl-dev \
#       libfontconfig-dev libfreetype-dev libx11-dev libxcb1-dev \
#       libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libasound2-dev \
#       libudev-dev libvulkan-dev vulkan-tools mesa-vulkan-drivers libgl1-mesa-dri
set -euo pipefail
cd "$(dirname "$0")"

profile=release
install_it=0
archive_it=0
desktop_shortcut=0
for arg in "$@"; do
    case "$arg" in
        "") ;;
        --debug) profile=debug ;;
        --archive) archive_it=1 ;;
        --install) install_it=1 ;;
        --desktop-shortcut) desktop_shortcut=1 ;;
        *)
            echo "Usage: ./build-linux.sh [--debug] [--archive] [--install] [--desktop-shortcut]" >&2
            exit 2
            ;;
    esac
done
if [ "$(uname)" != Linux ]; then
    echo "This builds openAE for Linux, on Linux. On Windows use build.ps1." >&2
    exit 1
fi
if ! command -v cargo >/dev/null; then
    echo "Rust is missing. Get it from https://rustup.rs and open a new terminal." >&2
    exit 1
fi
if ! command -v cc >/dev/null || ! command -v pkg-config >/dev/null; then
    echo "C build tools or pkg-config are missing (see the apt line at the top of this script)." >&2
    exit 1
fi

echo "Building openAE ($profile)..."
if [ "$profile" = release ]; then
    cargo build --release --locked --bin openae
else
    cargo build --locked --bin openae
fi

mkdir -p build
install -m 755 "target/$profile/openae" build/openae
echo "Built: build/openae"

if [ "$archive_it" = 1 ]; then
    arch=$(uname -m)
    case "$arch" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
    esac
    version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
    work=$(mktemp -d "${TMPDIR:-/tmp}/openae-build.XXXXXX")
    trap 'rm -rf "$work"' EXIT
    app="$work/openAE"
    mkdir -p "$app"
    install -m 755 "target/$profile/openae" "$app/openae"
    install -m 644 brand/icon-512.png "$app/openae.png"
    install -m 644 LICENSE "$app/LICENSE"
    cat >"$app/openAE.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=openAE
Comment=The Open Agentic Environment
Exec=openae %F
Icon=openae
Terminal=false
Categories=Development;
StartupWMClass=dev.openae.OpenAE
X-GNOME-UsesNotifications=true
EOF
    archive="build/openAE-linux-${arch}.tar.gz"
    tar -C "$work" -czf "$work/openAE-linux-${arch}.tar.gz" openAE
    mv "$work/openAE-linux-${arch}.tar.gz" "$archive"
    echo "Packaged: $archive (openAE ${version}, ${arch})"
fi

if [ "$install_it" = 1 ]; then
    app_id="dev.openae.OpenAE"
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    bin_dir="$HOME/.local/bin"
    mkdir -p "$bin_dir" "$data/applications" \
        "$data/icons/hicolor/128x128/apps" \
        "$data/icons/hicolor/256x256/apps" \
        "$data/icons/hicolor/512x512/apps" \
        "$data/icons/hicolor/scalable/apps"
    install -m 755 build/openae "$bin_dir/openae"
    install -m 644 brand/icon-128.png "$data/icons/hicolor/128x128/apps/$app_id.png"
    install -m 644 brand/icon-256.png "$data/icons/hicolor/256x256/apps/$app_id.png"
    install -m 644 brand/icon-512.png "$data/icons/hicolor/512x512/apps/$app_id.png"
    install -m 644 brand/icon.svg "$data/icons/hicolor/scalable/apps/$app_id.svg"
    desktop="$data/applications/$app_id.desktop"
    cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=openAE
Comment=Open Agentic Environment
Exec=$bin_dir/openae %U
Icon=$app_id
StartupWMClass=$app_id
Terminal=false
Categories=Development;
StartupNotify=true
EOF
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database -q "$data/applications" || true
    fi
    if command -v gtk-update-icon-cache >/dev/null; then
        gtk-update-icon-cache -q -t -f "$data/icons/hicolor" || true
    fi
    echo "Installed: $bin_dir/openae"
    echo "Installed: $desktop"

    if [ "$desktop_shortcut" = 1 ]; then
        desktop_dir="$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")"
        mkdir -p "$desktop_dir"
        shortcut="$desktop_dir/$app_id.desktop"
        install -m 755 "$desktop" "$shortcut"
        if command -v gio >/dev/null; then
            gio set "$shortcut" metadata::trusted true 2>/dev/null || true
        fi
        echo "Installed: $shortcut (right-click it and choose Allow Launching if GNOME asks)"
    fi

    # Ubuntu 23.10+ blocks unprivileged user namespaces for downloaded
    # browsers through AppArmor. Installing the profile keeps Chromium's
    # sandbox on; it asks for the administrator password once.
    restrict="/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
    if [ -r "$restrict" ] && [ "$(cat "$restrict")" = 1 ]; then
        if [ ! -f /etc/apparmor.d/openae-chromium ]; then
            if command -v sudo >/dev/null && command -v apparmor_parser >/dev/null; then
                echo "Installing the AppArmor profile for openAE's Chromium (asks for sudo)..."
                if sudo install -m 644 packaging/openae-chromium.apparmor /etc/apparmor.d/openae-chromium \
                    && sudo apparmor_parser -r /etc/apparmor.d/openae-chromium; then
                    echo "Installed: /etc/apparmor.d/openae-chromium"
                else
                    echo "Could not install the AppArmor profile; browser tabs need it for Chromium's sandbox." >&2
                fi
            else
                echo "AppArmor profile needed for browser tabs: sudo install -m 644 packaging/openae-chromium.apparmor /etc/apparmor.d/openae-chromium && sudo apparmor_parser -r /etc/apparmor.d/openae-chromium" >&2
            fi
        fi
    fi
fi
