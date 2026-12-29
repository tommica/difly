# Packaging

`cargo install --locked --path .` builds the GPUI application, including its `--help` and
`--version` CLI. Version tags continue to provide the Homebrew tap's source archives.
GPUI Kit enables runtime shaders, so packaging does not run a build-time Metal shader compiler.

Before publishing the next release, update the tap URL/checksum as usual and review its Linux
dependencies: pkgconf, fontconfig, freetype, libx11, libxcb, libxi, libxkbcommon, wayland,
and vulkan-loader. CI lists the Ubuntu development packages. The obsolete font license
installation must reference `assets/fonts/ComicMono-LICENSE.txt` rather than `OFL.txt`.
Do not update the live tap to unreleased source.

Linux packages should install `packaging/linux/difly.desktop` to `share/applications` and
`assets/icons/difly.svg` to `share/icons/hicolor/scalable/apps/difly.svg`. The application ID,
desktop file name and icon name all use `difly`. macOS registers the embedded icon at startup.

## Automated GitHub release

Pushing a `v*` tag runs [`.github/workflows/release.yml`](../.github/workflows/release.yml):

```sh
git tag v0.1.4
git push origin v0.1.4
```

That workflow builds release archives for macOS (Apple Silicon and Intel), Linux, and Windows,
publishes a GitHub Release with checksums, and—when configured—updates
[`tommica/homebrew-tap`](https://github.com/tommica/homebrew-tap) `Formula/difly.rb` to point at
the new prebuilt assets.

To exercise the build matrix without publishing, use **Actions → Release → Run workflow** and
provide a version (no `v` prefix). Workflow artifacts contain the same archives and `.sha256`
files; GitHub Release and tap updates are skipped.

### One-time `HOMEBREW_TAP_TOKEN`

In the difly repository, add a fine-grained personal access token as
`HOMEBREW_TAP_TOKEN` (Settings → Secrets and variables → Actions):

- Repository access: only `tommica/homebrew-tap`
- Permissions: **Contents: Read and write**

If the secret is missing, the release still completes; the tap job logs a notice and exits cleanly.