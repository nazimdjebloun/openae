#!/usr/bin/env bash
# System packages the Linux CI runners need to build openAE and its headless
# UI tests (GPUI/GPUI Kit, aws-lc-rs, syntect/onig, bundled SQLite, browser).
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive

sudo apt-get -o Acquire::Retries=3 update
sudo apt-get -o Acquire::Retries=3 install -y --no-install-recommends \
    build-essential pkg-config cmake clang libclang-dev libssl-dev \
    libfontconfig1-dev libfreetype-dev \
    libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-dev libx11-xcb-dev \
    libxcb1-dev libxcb-xkb-dev libxcb-icccm4-dev libxcb-image0-dev \
    libxcb-keysyms1-dev libxcb-randr0-dev libxcb-render0-dev \
    libxcb-render-util0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libxcursor-dev libxrandr-dev libxi-dev libxinerama-dev \
    libgl1-mesa-dev libegl1-mesa-dev libgl1-mesa-dri \
    libvulkan-dev mesa-vulkan-drivers libasound2-dev libudev-dev \
    xvfb unzip curl
