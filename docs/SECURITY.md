# Security

## What protects the accounts

- Secrets (cookie, password, 2FA secret) are sealed in the database with XSalsa20-Poly1305 under
  a random 32-byte key in `vault.key`; plain fields (names, groups) are not secret.
- `vault.key`, the database and the log are owner-only on Linux (0600, folder 0700). On Windows
  they sit in the user's own `%APPDATA%\Alyae` (or the portable `data` folder).
- Helpers get secrets on stdin, never on the command line. Values put into an action's command
  template are one quoted argument each (on Windows a value with `" % ! ^` is refused).
- The Log in window gives the saved password only to `https://www.roblox.com`'s own top page.
- Roblox calls go only to fixed `https://*.roblox.com` addresses.
- Accounts files (`.alyae`) are sealed with Argon2id (64 MiB, 3 passes) + XSalsa20-Poly1305; the
  header is inside the sealed part, so a file edited to weaker settings refuses to open.
  Importing one names every account that carries a launch command.

## Known limits

- Anyone with both `vault.key` and the database has every secret: on a shared PC or a USB
  stick, the folder is the key.
- Copied secrets stay in the clipboard, and Windows' clipboard history (Win+V) keeps them.
- Roblox on Linux: Mocktail needs the cookie in an owner-only file while the account plays; it is
  removed when the game ends. A killed helper leaves it until the next start.
- The Windows build is unsigned: SmartScreen warns. Download it only from this repository's
  release page.
- Modules are trusted code: a module folder can name any helper program.
