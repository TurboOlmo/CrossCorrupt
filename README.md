# CrossCorrupt
Cross platform file / folder corrupting tool, written in Rust with [egui](https://github.com/emilk/egui).

## About
This is a general purpose file corruption program. It's inspired by the [Vinesauce ROM corruptor](https://github.com/Rikerz/VRC) but designed to be cross platform. The Vinesauce Corruptor is for Windows only. CrossCorrupt was originally written in C# with Eto.Forms; this fork is a rewrite in Rust that builds into a single self-contained executable, with no runtime (.NET, Mono, Java, Python) to install.
 The program corrupts files on the byte level, so any file, binary or not, should work. 

> [!NOTE]
> **AI disclosure:** the Rust rewrite in this fork, including its code, build setup and this README, was written by [Claude](https://claude.com/claude-code) (an AI model made by Anthropic) at the direction of TurboOlmo, who didn't write the code by hand. The original C# version was written by Ravbug and Broshan.

## Features
- Byte corrupt any file (insert, replace, delete byte)
- Corrupt entire folders (choose which file types to corrupt / not to corrupt)
- Folder scramble: randomize the names of the items in a folder (for messing up textures / sounds)
- Auto randomize settings, with configuration
- On Linux, one click adds CrossCorrupt to your application launcher ("Add to Launcher" at the top right)

The original project's [Wiki](https://github.com/Ravbug/CrossCorrupt/wiki) has a more detailed feature list.

## Screenshots
![CrossCorrupt corruption settings](docs/screenshot.png)

## How to install
Download the file for your system from the [Releases](https://github.com/TurboOlmo/CrossCorrupt/releases) page. There is nothing to install: it's a single program you can put anywhere.

- **Linux:** extract `crosscorrupt-linux-x86_64.tar.gz` and run `crosscorrupt`. Put it wherever you like to keep it, then click "Add to Launcher" so it shows up in your app menu. If you move it later, the button changes to "Update Launcher Entry". To take it out again, use Help → Remove from Application Launcher.
- **Windows:** extract `crosscorrupt-windows-x86_64.zip` and run `crosscorrupt.exe`. SmartScreen may warn about an unrecognized app; choose "More info", then "Run anyway".
- **macOS:** extract `crosscorrupt-macos-universal.zip` and move `CrossCorrupt.app` to Applications. The app isn't signed, so the first time, right-click it and choose Open (or run `xattr -dr com.apple.quarantine CrossCorrupt.app`).

Only the Linux build has been tested so far. The Windows and macOS builds are produced automatically and should work, but if they don't, please open an issue.

You can also build it yourself (see below). In the app, Help → Check for Updates opens the Releases page.

## System requirements
- Linux (X11 or Wayland), Windows 10 or later, or macOS 11 or later
- On Linux, file pickers use the desktop's file chooser portal (`xdg-desktop-portal`), which KDE, GNOME and most desktops already have

## Compiling it yourself
Install Rust from [rustup.rs](https://rustup.rs), then from this folder:

```
cargo run --release
```

The executable ends up in `target/release/crosscorrupt` (`crosscorrupt.exe` on Windows). Run the tests with `cargo test`.

On Linux you need a C compiler and a few development headers. On Debian/Ubuntu:

```
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev libgl1-mesa-dev
```

On Fedora: `sudo dnf install gcc pkgconf-pkg-config libxkbcommon-devel wayland-devel mesa-libGL-devel`

New releases are built by GitHub Actions (`.github/workflows/release.yml`) whenever a tag like `v2.0.0` is pushed.

Dependency versions in `Cargo.toml` are minimums, and `Cargo.lock` records the exact versions that were last tested, so a build keeps working years later. To move to newer compatible releases, run `cargo update`.

 ## Issue reporting
 Please use the [Issues](https://github.com/TurboOlmo/CrossCorrupt/issues) section of this repository to report bugs. Ensure to provide what your settings are, details about your system, and about the files you are trying to corrupt. 
 Without adequate information, we cannot fix issues.
