#!/usr/bin/env bash
# Install the bundled executable or compile a locked release from source.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }
case "${1:-}" in
  --help|-h) echo "Usage: ./install.sh [--build]   Install for the current Linux user"; exit 0 ;;
  --build|"") ;;
  *) die "Unknown option. Try ./install.sh --help" ;;
esac
[[ "$(uname -s)" == Linux ]] || die "This installer supports Linux."
[[ "$EUID" != 0 ]] || die "Run as your normal user, without sudo."
for tool in curl pgrep xdg-open install; do
  command -v "$tool" >/dev/null || die "Install $tool first. See README.md."
done
if [[ "${1:-}" == --build || ! -f ./repo-manager ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
  command -v cargo >/dev/null || die "Install stable Rust and Cargo or download the binary release."
  command -v pkg-config >/dev/null && pkg-config --exists gtk4 || die "Install pkg-config and GTK 4 development files."
  cargo build --release --locked --target-dir target
  binary=target/release/repo-manager
else
  [[ "$(uname -m)" == x86_64 ]] || die "Bundled binary requires x86-64. Try ./install.sh --build"
  binary=./repo-manager
fi
if command -v ldd >/dev/null; then
  libs=$(LC_ALL=C ldd "$binary" 2>&1) || die "$libs"
  if [[ "$libs" == *"not found"* ]]; then
    printf '%s\n' "$libs" >&2
    die "Missing runtime libraries. Install GTK 4 or run ./install.sh --build."
  fi
fi
bindir="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
app=io.local.RepoManager
mkdir -p "$bindir" "$data/applications" "$data/icons/hicolor/scalable/apps"
temp_bin=$(mktemp "$bindir/.repo-manager.XXXXXX")
desktop=$(mktemp "$data/applications/.repo-manager.XXXXXX.desktop")
trap 'rm -- "$temp_bin" "$desktop" 2>/dev/null || true' EXIT
install -m755 "$binary" "$temp_bin"
install -m644 src/logo.svg "$data/icons/hicolor/scalable/apps/$app.svg"
cat > "$desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=R.E.P.O. Mod Manager
Comment=Browse and manage Thunderstore mods for R.E.P.O.
Exec="$bindir/repo-manager"
Icon=$app
Terminal=false
Categories=Game;
StartupWMClass=io.local.RepoManager
DESKTOP
chmod 644 "$desktop"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$desktop"; fi
mv -f -- "$temp_bin" "$bindir/repo-manager"
mv -f -- "$desktop" "$data/applications/$app.desktop"
trap - EXIT
if command -v update-desktop-database >/dev/null; then update-desktop-database "$data/applications" || true; fi
printf 'Installed R.E.P.O. Mod Manager. Reopen it from the application menu or run "%s/repo-manager".\n' "$bindir"
