# R.E.P.O. Mod Manager for Linux

A native Rust and GTK 4 desktop app for managing [Thunderstore mods for R.E.P.O.](https://thunderstore.io/c/repo/) on Steam and Proton. Browse the catalog, install dependencies, repair missing files and share a mod list with friends.

**[Download for Linux x86-64](https://github.com/ACHRAF012006/repo-mod-manager/releases/latest/download/REPO-Manager-Linux-x86_64.tar.gz)** · [All releases](https://github.com/ACHRAF012006/repo-mod-manager/releases) · [Build from source](#build-from-source)

![Discover page with search, category filters, mod icons and install buttons](docs/discover.png)

## Download and install

1. Install R.E.P.O. through Steam. Launch it once using Proton, then close the game.
2. Download **REPO-Manager-Linux-x86_64.tar.gz** from [Releases](https://github.com/ACHRAF012006/repo-mod-manager/releases/latest). Choose the named archive for the ready-to-run executable.
3. Extract the archive. Open a terminal in the extracted **REPO-Manager** folder and run `./install.sh` as your normal user.
4. Open **R.E.P.O. Mod Manager** from the applications menu or run `~/.local/bin/repo-manager`.

The installer writes to your user account. It does not require sudo or change the game folder. Running it again updates the app. Close and reopen the manager after updating.

### Terminal download with checksum verification

Run these commands together in Bash. They download the archive and its SHA-256 checksum into a new temporary directory.

```bash
set -e
workdir=$(mktemp -d)
cd "$workdir"
base=https://github.com/ACHRAF012006/repo-mod-manager/releases/latest/download
file=REPO-Manager-Linux-x86_64.tar.gz
curl -fLO "$base/$file"
curl -fLO "$base/$file.sha256"
sha256sum -c "$file.sha256"
tar -xzf "$file"
cd REPO-Manager
./install.sh
```

### Requirements

The binary is built on CachyOS for x86-64 Linux. It requires GTK 4, curl, pgrep and xdg-open. Install missing dependencies with your distribution's package manager.

| Distribution | Runtime packages |
| --- | --- |
| CachyOS / Arch | `sudo pacman -S --needed gtk4 curl procps-ng xdg-utils` |
| Ubuntu 24.04 | `sudo apt install libgtk-4-1 curl procps xdg-utils` |
| Fedora | `sudo dnf install gtk4 curl procps-ng xdg-utils` |

If you see a missing GLIBC version or GTK symbol, [build locally](#build-from-source). Other distributions have not been tested.

## Set up Steam

In **Steam → Library → R.E.P.O. → Properties → General → Launch Options**, enter the following for a standard Proton setup.

```text
WINEDLLOVERRIDES="winhttp.dll=n,b" %command%
```

Keep a copy of any existing custom options. The manager opens Steam using app ID 3241660 and leaves these settings alone. It checks normal Steam, Flatpak and Snap library locations. If detection fails, close the manager and start it with the directory containing REPO.exe.

```bash
REPO_DIR="/path/to/steamapps/common/REPO" ~/.local/bin/repo-manager
```

## Using the manager

| View | What you can do |
| --- | --- |
| Discover | Press Ctrl+F to search by name or author. Filter by category and sort by rating, name or size. Open a package's external link to review it before installing. |
| Installed | Review local versions, compatibility warnings and dependencies. Remove managed mods. Manual DLLs are listed as read-only here. |
| Updates | Use Refresh catalog to check for new versions. Review individual updates or use Update all. |
| Check packages | Restore missing managed files and dependencies. The app also checks on startup and before launching from the manager. |

Close the game before changing mods. **Mods run code on your computer.** Only install packages you trust. The compatibility scan looks for references to missing game methods and fields without executing plugin DLLs. A clean scan cannot guarantee compatibility.

### Share and import

1. Open **Share mods**. For manual installs, **Match manual mods** compares local DLL hashes with candidate package downloads using the last BepInEx log and manifests.
2. Select mods and choose **Preview code**. Dependencies are included automatically.
3. Use **Copy code** to send a portable `REPO1-` code to another copy of this app. Alternatively, **Upload to Thunderstore** sends the package list and versions to Thunderstore for a short profile UUID. Anyone with the code can read that list. The app excludes saves, configs and local files from exports.
4. Your friend opens **Import code**, pastes the full code and reviews the changes. Internet access is required for package downloads.

**Confirming an import replaces all active plugins and patchers, including manual installs.** The previous folders are backed up first. Local settings stay in place. Shared configs are ignored. An import can downgrade installed mods. The app prefers shared versions, maps legacy package IDs to their maintained equivalents and skips unresolved mods. It refuses to replace the active set if only the loader remains. Profiles are limited to 200 packages.

### Repair and backups

The manager installs standard BepInEx plugins and patchers in the game directory. Keep the hidden `.repo-manager.json` file there. When required packages are unavailable, automatic repair can back up and remove affected managed mods and their dependents. Timeouts, cancelled reviews and local file conflicts stop the operation. Missing-script warnings alone never trigger removal.

Open **Game folder** and press **Ctrl+H** to see hidden `.repo-backup-*` folders. A full replacement backup lists both `BepInEx/plugins` and `BepInEx/patchers` in `added.json`. To restore one, close the game, move the current two directories and `.repo-manager.json` aside, then copy the matching folders and database from the backup to their original locations. For individual changes, restore just the affected files and corresponding database. Keep separate backups of game saves.

### Troubleshooting

- **Mods do not load** — Check Steam launch options, then look in `BepInEx/LogOutput.log` for missing dependencies.
- **Duplicate DLL** — Back up the existing manual mod and its assets outside the game folder before installing the managed copy.
- **Missing packages** — Close R.E.P.O. and choose **Check packages**. If the catalog is unavailable, retry after the connection recovers.
- **Startup problems after importing** — Check compatibility warnings and restore your previous mod set if necessary. Friends should use matching versions for multiplayer.

## Build from source

Install Git, a current stable Rust toolchain with Cargo, a C compiler, pkg-config and GTK 4 development files. On Arch or CachyOS, install `base-devel gtk4 git rust`. On Ubuntu, install `build-essential libgtk-4-dev pkg-config git` and a recent stable Rust toolchain. On Fedora, install `gcc gtk4-devel pkgconf-pkg-config git` and Rust.

```bash
git clone https://github.com/ACHRAF012006/repo-mod-manager.git
cd repo-mod-manager
./install.sh --build
```

The installer uses `cargo build --release --locked`. For development, use `cargo run --locked`. Run `cargo test --locked` for offline tests. Optional integration tests require a graphical session, internet access and a populated R.E.P.O. installation. They exercise local game detection, GTK, downloading packages and importing into temporary directories. Use a disposable game copy when running integration tests.

## Uninstall the app

Close the manager and remove `~/.local/bin/repo-manager`, `~/.local/share/applications/io.local.RepoManager.desktop` and `~/.local/share/icons/hicolor/scalable/apps/io.local.RepoManager.svg`. If you set XDG_DATA_HOME, use that folder in place of `~/.local/share`. The catalog and artwork cache is in `~/.cache/repo-manager`. Removing the app leaves game mods and backups in place.

---

Independent community project. This app is unaffiliated with semiwork, Steam and Thunderstore. Package artwork and descriptions come from Thunderstore. No game files or mod packages are bundled.
