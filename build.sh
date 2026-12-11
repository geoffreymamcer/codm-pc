#!/usr/bin/env bash
# Builds dist/CODM-PC-Setup-<version>.exe on Linux (or GitHub Actions).
# Bundles a full Windows Python, all packages, the scrcpy server and adb,
# so the PC needs nothing installed. Needs: python3, pip, curl, unzip, makensis.
set -euo pipefail
cd "$(dirname "$0")"

VERSION="${1:-$(python3 -c 'import version; print(version.VERSION)')}"
PY_VERSION="3.13.17"
SERVER_VERSION="5.0.1"
SERVER_SHA256="764eb6f79811d5211fe9df341120882ba9994c7a61b897d7bf3fb662e53bc536"

STAGE="build/stage"
rm -rf build dist
mkdir -p "$STAGE/app/bin" "$STAGE/python" build/dl dist

echo "== Windows Python $PY_VERSION"
curl -fsSL -o build/dl/python.nupkg \
  "https://api.nuget.org/v3-flatcontainer/python/$PY_VERSION/python.$PY_VERSION.nupkg"
unzip -q build/dl/python.nupkg 'tools/*' -d build/dl/py
cp -r build/dl/py/tools/. "$STAGE/python/"

echo "== Packages (Windows wheels)"
python3 -m pip install --quiet --no-compile --target "$STAGE/python/Lib/site-packages" \
  --platform win_amd64 --only-binary=:all: --python-version 3.13 --implementation cp \
  -r requirements.txt

echo "== App files"
cp codmpc.py device.py keymapper.py audio.py home.py updater.py README.md icon.ico "$STAGE/app/"
cp -r keymaps "$STAGE/app/"
sed "s/^VERSION = .*/VERSION = \"$VERSION\"/" version.py > "$STAGE/app/version.py"

echo "== scrcpy server v$SERVER_VERSION"
curl -fsSL -o "$STAGE/app/bin/scrcpy-server-v$SERVER_VERSION" \
  "https://github.com/Genymobile/scrcpy/releases/download/v$SERVER_VERSION/scrcpy-server-v$SERVER_VERSION"
echo "$SERVER_SHA256  $STAGE/app/bin/scrcpy-server-v$SERVER_VERSION" | sha256sum -c -

echo "== adb (platform-tools)"
if curl -fsSL -o build/dl/pt.zip https://dl.google.com/android/repository/platform-tools-latest-windows.zip; then
  unzip -q build/dl/pt.zip -d "$STAGE/app/bin"
else
  echo "WARNING: could not download platform-tools; the app will fetch adb on first run"
fi

echo "== Installer"
makensis -V2 -DVERSION="$VERSION" -DSTAGE="$PWD/$STAGE" \
  -DOUTFILE="$PWD/dist/CODM-PC-Setup-$VERSION.exe" installer/codm-pc.nsi
ls -la dist
