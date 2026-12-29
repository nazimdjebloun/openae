#!/usr/bin/env bash
# Runtime libraries chrome-headless-shell needs, beyond the build packages in
# linux-deps.sh.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive

sudo apt-get -o Acquire::Retries=3 install -y --no-install-recommends \
    apparmor \
    libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 libcairo2 \
    libcups2t64 libdbus-1-3 libdrm2 libexpat1 libfontconfig1 libgbm1 \
    libglib2.0-0t64 libgtk-3-0t64 libnspr4 libnss3 libpango-1.0-0 \
    libx11-6 libxcomposite1 libxdamage1 libxext6 libxfixes3 libxrandr2 \
    libxrender1 libxshmfence1 libxss1 libxtst6
