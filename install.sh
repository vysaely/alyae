#!/bin/sh
# Builds Alyae and installs it for this user: ~/.local/bin, ~/.local/share/alyae/modules, a launcher entry.
# ./install.sh --uninstall removes the program (accounts in ~/.local/share/alyae are kept).
set -eu
cd "$(dirname "$0")"
BIN="$HOME/.local/bin"
SHARE="$HOME/.local/share"
if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN/alyae" "$BIN/alyae-roblox" "$BIN/alyae-roblox-login" "$SHARE/applications/alyae.desktop" \
        "$SHARE/icons/hicolor/256x256/apps/alyae.png"
    rm -rf "$SHARE/alyae/modules"
    echo "Alyae removed; accounts kept in $SHARE/alyae"
    exit 0
fi
cargo build --release
mkdir -p "$BIN" "$SHARE/alyae/modules" "$SHARE/applications"
install -m755 target/release/alyae target/release/alyae-roblox "$BIN/"
# Roblox's Log in window uses the system web view
if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists webkit2gtk-4.1; then
    cargo build --release -p alyae-roblox-login
    install -m755 target/release/alyae-roblox-login "$BIN/"
else
    echo "Roblox Log in needs pkg-config and webkit2gtk-4.1; the rest works without it:"
    echo "  Arch:          sudo pacman -S --needed pkgconf webkit2gtk-4.1"
    echo "  Debian/Ubuntu: sudo apt install pkg-config libwebkit2gtk-4.1-dev"
    echo "  Fedora:        sudo dnf install pkgconf-pkg-config webkit2gtk4.1-devel"
fi
for m in modules/*/; do
    name=$(basename "$m")
    case "$name" in *-windows) continue ;; esac
    mkdir -p "$SHARE/alyae/modules/$name"
    install -m644 "$m/module.toml" "$SHARE/alyae/modules/$name/module.toml"
    # pictures the module ships for its picture fields (Roblox: a shift-lock cursor)
    for pic in "$m"/*/*.png; do
        [ -e "$pic" ] || continue
        sub=$(basename "$(dirname "$pic")")
        mkdir -p "$SHARE/alyae/modules/$name/$sub"
        install -m644 "$pic" "$SHARE/alyae/modules/$name/$sub/"
    done
    # Roblox: Mocktail's build.sh and patches, for Alyae's Build Mocktail button; the old copy goes
    # first, so a patch removed here is not applied from there
    if [ -d "$m/mocktail" ]; then
        rm -rf "$SHARE/alyae/modules/$name/mocktail"
        cp -R "$m/mocktail" "$SHARE/alyae/modules/$name/mocktail"
    fi
done
mkdir -p "$SHARE/icons/hicolor/256x256/apps"
install -m644 assets/alyae.png "$SHARE/icons/hicolor/256x256/apps/alyae.png"
cat > "$SHARE/applications/alyae.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Alyae
Comment=Game accounts
Exec=$BIN/alyae
Icon=alyae
Categories=Game;Utility;
StartupWMClass=alyae
DESK
update-desktop-database "$SHARE/applications" 2>/dev/null || true
echo "Alyae installed: $BIN/alyae"
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "Note: $BIN is not in PATH (start Alyae from your app menu, or add $BIN to PATH)" ;;
esac
