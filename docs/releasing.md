# Building and releasing

The repository lives on our Gitea and is push-mirrored to GitHub, where GitHub Actions build it
(`.github/workflows/`). The mirror forwards commits and tags.

## Checks on every push

| Workflow | Runs when a push to master or a pull request touches | Does |
|---|---|---|
| `client.yml` | `client/`, `shared/`, `patches/`, `Cargo.toml`, `Cargo.lock` | fmt, clippy, tests on Windows and Linux |
| `server.yml` | `server/`, `shared/`, `Cargo.toml`, `Cargo.lock` | fmt, clippy, tests on Linux |

A push that only changes docs runs nothing. Compiled dependencies are cached by runs on master, so later
runs only compile our own crates.

## Versions

Client and server are released separately, each with its own [semver](https://semver.org/) version:

- client: `version` in `client/sanirc/Cargo.toml`, released by a `client-v<version>` tag;
- server: `version` in `server/sanircd/Cargo.toml`, released by a `server-v<version>` tag.

The library crates keep the workspace version and aren't released on their own. A change in `shared/` that
matters to both sides gets a release on both.

## Making a release

1. Set the new version in `client/sanirc/Cargo.toml` (or `server/sanircd/Cargo.toml`), commit, push.
2. Tag that commit and push the tag:

   ```sh
   git tag client-v0.2.0
   git push origin client-v0.2.0
   ```

   Commit and tag can be pushed together: the release workflow runs the tests itself and stops if they fail,
   or if the tag doesn't match the version in `Cargo.toml`.
3. The workflow drafts a GitHub release with the files below and `SHA256SUMS.txt`. Check it, write the notes,
   publish.

Release builds compile everything from scratch (caches don't carry over between tags), which takes a while.

## What a release contains

**Client** (`release-client.yml`):

| File | What |
|---|---|
| `sanirc-<v>-windows-x64-setup.exe` | Installer (Inno Setup, `client/sanirc/packaging/sanirc.iss`): per user without admin rights, or for everyone; Start menu entry, optional desktop icon, uninstaller. Settings stay in the per-user folders. |
| `sanirc-<v>-windows-x64-portable.zip` | Portable copy: one folder with `sanirc.exe`, `portable.txt` and `LICENSE.txt` |
| `sanirc-<v>-linux-x86_64-portable.zip` | The same for Linux. Needs the usual desktop libraries (xcb, xkbcommon; Wayland and Vulkan at run time). Without `portable.txt` it uses the per-user folders. |

**Server** (`release-server.yml`): `sanircd-<v>-linux-x86_64.tar.gz` and `sanircd-<v>-linux-aarch64.tar.gz`,
static (musl) binaries that run on any Linux, with `sanircd.example.toml` and `LICENSE`.

Everything is under the GPL, version 3 or later (`LICENSE`); each archive and the installer carry a copy.

## Building the installer by hand

On Windows with [Inno Setup](https://jrsoftware.org/isinfo.php) installed, after `cargo build --release -p sanirc`:

```sh
iscc /DAppVersion=0.1.0 client\sanirc\packaging\sanirc.iss
```

The installer lands in `client\sanirc\packaging\Output\`.
