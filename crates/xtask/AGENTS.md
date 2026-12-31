# `xtask` Agents & Architecture

## Responsibilities
Development commands that need more than a Cargo alias can do. It is never shipped, and nothing depends on it.

## Commands
- **`cargo install-app`**: Builds a release from the working tree, uncommitted changes included, and installs it to `~/.local/boxxy-terminal` over the installed Boxxy. It runs `scripts/build_release.sh` and then `scripts/install.sh`, which takes the archive from `BOXXY_RELEASE_URL` (a `file://` address, so it needs `curl`).

## Invariants
- The two scripts decide how Boxxy is built and installed. Change them, not this crate, so that a local install stays the same as a real one.
- The only difference is `BOXXY_LOCAL_BUILD=1`, which skips the glibc limit: the archive only has to run on this system. Never publish it.
- No dependencies, so that it compiles at once. No Rune.
