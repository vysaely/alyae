# Alyae

An account manager for Roblox and other games on Linux and Windows, with passwords, cookies and
2FA secrets kept encrypted.

## Download

- Windows: [Alyae-portable.zip](https://github.com/vysaely/alyae/releases/tag/portable). Unzip
  and run `alyae.exe`.
- Linux: [Alyae-linux-x86_64.tar.gz](https://github.com/vysaely/alyae/releases/tag/portable).
  Unpack and run `./alyae`; `README-linux.txt` inside lists what it needs.

## Build from source (Linux)

Needs Rust and `webkit2gtk-4.1`.

```bash
git clone https://github.com/vysaely/alyae.git
cd alyae
./install.sh
```

## Licence

[GPL-3.0](LICENSE). The patches in `modules/roblox-linux/mocktail/` change Mocktail, which is
Apache-2.0, and are Apache-2.0 as well.
