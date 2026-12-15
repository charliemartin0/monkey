# Packaging

Launcher and icon metadata for the two binaries this workspace builds: `monkey`
(the Rune window) and `monkeyd` (the daemon).

There is no `otter-monkey` package yet. This tree is what one will install from,
and it is hand-installable in the meantime.

## Linux

```text
linux/
  monkey.desktop                        the window's launcher entry
  icons/hicolor/<size>/apps/monkey.png  16, 24, 32, 48, 64, 128, 256, 512
```

The icons are verbatim copies of `brand/assets/icons/graphite-<size>.png` — the
approved brand pack's app-icon treatment, not a re-encode. `Icon=monkey` resolves
through the hicolor theme, so no path appears in the desktop entry.

Install for one user:

```sh
install -Dm644 packaging/linux/monkey.desktop \
  "$HOME/.local/share/applications/monkey.desktop"
for size in 16 24 32 48 64 128 256 512; do
  install -Dm644 "packaging/linux/icons/hicolor/${size}x${size}/apps/monkey.png" \
    "$HOME/.local/share/icons/hicolor/${size}x${size}/apps/monkey.png"
done
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor"   # optional
```

A system install uses the same paths under `/usr/share`, and `Exec=monkey` on
`PATH`. `monkey` is a client: `monkeyd` must already be running (see the README).

`StartupWMClass=monkey` matches what the window advertises: Rune passes no window
class of its own, so winit falls back to the executable's name.

No dependency was added to produce any of this: the icons are the pack's files and
the desktop entry is a static text file.

## Not here yet

- **No Windows or macOS bundle.** Nothing in this repository builds either, so
  `.ico`/`.icns` and their metadata would be guesses. When a bundle exists, the
  pack's 512 px graphite icon is the source; producing the derived formats needs
  an image tool, and that dependency should be justified at that point.
- **No favicon.** There is no web surface to serve one.
- **No `monkeyd` unit or service file.** The daemon's install path
  (`/var/lib/otter/monkey`) is described in the README but no package owns it yet.
- **No registry publish, and no Otter package.** A `vMAJOR.MINOR.PATCH` tag
  attaches `monkey`, `monkeyd` and `SHA256SUMS` to a GitHub release. That is
  the release path; it is not a package.
