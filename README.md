# Alyae

An account manager for Roblox and other games on Linux and Windows, with passwords, cookies and
2FA secrets kept encrypted.

## Download

- Windows: [Alyae-portable.zip](https://github.com/vysaely/alyae/releases/tag/portable). Unzip
  and run `alyae.exe`.
- Linux: [Alyae-linux-x86_64.tar.gz](https://github.com/vysaely/alyae/releases/tag/portable).
  Unpack and run `./alyae`; `README-linux.txt` inside lists what it needs.

## Build from source (Linux)

Needs Rust 1.85 or newer, a C compiler, `pkg-config`, GTK 3 and WebKitGTK 4.1:

- Arch: `sudo pacman -S --needed rust base-devel gtk3 webkit2gtk-4.1`
- Debian/Ubuntu: `sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev` (Rust from rustup.rs)
- Fedora: `sudo dnf install gcc pkgconf-pkg-config gtk3-devel webkit2gtk4.1-devel` (Rust from rustup.rs)

```bash
git clone https://github.com/vysaely/alyae.git
cd alyae
./install.sh
```

Playing Roblox on Linux also needs Mocktail; Alyae's Build Mocktail button builds it and lists the
packages it needs (`modules/roblox-linux/mocktail/build.sh`).

## Licence

[GPL-3.0](LICENSE). The patches in `modules/roblox-linux/mocktail/` change Mocktail, which is
Apache-2.0, and are Apache-2.0 as well.
