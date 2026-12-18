#!/usr/bin/env bash
#
# install.sh — one command that puts Monkey on a Linux or macOS laptop.
#
#   git clone https://github.com/charliemartin0/monkey && monkey/scripts/install.sh
#
# What it does, stopping loudly at the first thing it cannot do:
#   1. finds Cargo, offering to install Rust through rustup with consent;
#   2. clones this repository when it is not already on the machine;
#   3. builds monkey and monkeyd --release inside the checkout's own target dir;
#   4. installs exactly those two binaries into ~/.local/bin, atomically, and
#      never over a file that is not one of ours;
#   5. makes the default state root with owner-only permissions;
#   6. prints what to do next.
#
# No telemetry, no sudo, no secrets read or printed. Environment overrides:
#   MONKEY_SRC    where the checkout lives (default ~/Projects/monkey)
#   MONKEY_STATE  the state root (default ~/.local/share/monkey)
#   BIN_DIR       where the binaries install (default ~/.local/bin)

set -euo pipefail

say() { printf '\n== %s\n' "$1"; }
note() { printf '   %s\n' "$1"; }
die() { printf 'install: %s\n' "$1" >&2; exit 1; }

repo=monkey
readonly url=https://github.com/charliemartin0/monkey.git

case "$(uname)" in
    Linux|Darwin) ;;
    *) die "this script installs on Linux and macOS; found $(uname)" ;;
esac
command -v git >/dev/null 2>&1 || die "git is required and not on PATH; install it and run this again"

home=${HOME:-$(cd ~ && pwd)}
[ -n "$home" ] || die "HOME is not set; run this from a normal shell"
src=${MONKEY_SRC:-"$home/Projects/monkey"}
bin_dir=${BIN_DIR:-"$home/.local/bin"}
state=${MONKEY_STATE:-"${XDG_DATA_HOME:-"$home/.local/share"}/monkey"}

# 1. Cargo ------------------------------------------------------------------
say "Rust toolchain"
if command -v cargo >/dev/null 2>&1; then
    note "using $(command -v cargo)"
else
    if [ ! -t 0 ]; then
        die "cargo is not on PATH and there is no terminal to ask you. Install Rust \
(rustup is the usual way), then run this script again"
    fi
    printf 'install: cargo is not on PATH.\ninstall: install Rust through rustup now? [y/N] '
    read -r answer
    case "$answer" in
        y|Y|yes|YES)
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable \
                || die "rustup failed; install Rust yourself, then run this script again"
            # shellcheck disable=SC1091
            . "$home/.cargo/env" || die "installed rustup but ~/.cargo/env did not load"
            ;;
        *)
            die "no cargo, no build; install Rust and run this script again when you want it"
            ;;
    esac
fi
cargo --version >/dev/null 2>&1 || die "cargo is on PATH but does not run; reinstall Rust"

# 2. Checkout ----------------------------------------------------------------
say "checkout"
if [ -d "$src/.git" ]; then
    note "using the checkout already at $src"
else
    if [ -e "$src" ]; then
        die "$src exists and is not a git checkout; move it aside or set MONKEY_SRC"
    fi
    note "cloning $url into $src"
    git clone --quiet "$url" "$src" \
        || die "clone failed: $url. If it is private, sign in to GitHub first and retry \
(gh auth login, or git credentials for HTTPS)"
fi
[ -f "$src/Cargo.toml" ] || die "$src has no Cargo.toml; is it the Monkey repository?"

# 3. Release build -------------------------------------------------------------
say "release build"
cd "$src"
cargo build --release || die "the release build failed; scroll up for the compiler's own error"
for name in monkey monkeyd; do
    [ -x "target/release/$name" ] || die "the build produced no $name; expected target/release/$name"
done
version=$(./target/release/monkeyd --version || true)
note "built ${version:-monkeyd}"

# 4. Install exactly these two binaries ----------------------------------------
say "into $bin_dir"
mkdir -p "$bin_dir" || die "cannot create $bin_dir"
for name in monkey monkeyd; do
    built="$src/target/release/$name"
    dest="$bin_dir/$name"
    staged="$bin_dir/.$name.new.$$"
    if [ -e "$dest" ]; then
        if "$dest" --version 2>/dev/null | grep -qi "$repo"; then
            : # our own binary: this install replaces it
        elif [ -t 0 ]; then
            printf 'install: %s exists and does not look like Monkey. Replace it? [y/N] ' "$dest"
            read -r answer
            case "$answer" in
                y|Y|yes|YES) ;;
                *) die "kept the existing $dest; move it aside and run this again" ;;
            esac
        else
            die "$dest exists and is not one of ours; refusing to touch it (no terminal to ask)"
        fi
    fi
    # copy beside the destination, then rename into place: a crash never
    # leaves a half-written binary
    cp "$built" "$staged" || die "cannot copy $built to $bin_dir"
    chmod 755 "$staged"
    mv -f "$staged" "$dest" || { rm -f "$staged"; die "cannot move the new $name into place"; }
    note "$name -> $dest"
done

# 5. State root ---------------------------------------------------------------
say "state root at $state"
mkdir -p "$state" || die "cannot create the state root $state"
chmod 700 "$state" || die "cannot set owner-only permissions on $state; check its folder"
note "owner-only permissions"

# 6. Next steps ---------------------------------------------------------------
say "next steps"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) note "$bin_dir is not on PATH; add it to your shell's profile and open a new shell" ;;
esac
cat <<EOF

  check the machine, and fix what it names:
      $bin_dir/monkeyd --state '$state' doctor

  configure the model endpoint and its key (omp 19.6.1 is the engine):
      $bin_dir/monkeyd config set --base-url URL --model MODEL
      $bin_dir/monkeyd config key          # pasted once, stored 0600

  start the daemon, then open the window:
      $bin_dir/monkeyd --state '$state' serve
      $bin_dir/monkey

EOF
printf 'install: done.\n'
