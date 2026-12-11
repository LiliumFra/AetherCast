# Website and icon design research

A metadata screen on 11 December 2026 identified **206 distinct public,
non-archived GitHub repositories** across six searches (video editing,
streaming, Rust desktop, design systems, audio editing, and packaging).
The screen found candidates; it was not a line-by-line audit. The focused
review read **19 primary files from 14 projects**.

| Decision | Verified reference | Applied here |
| --- | --- | --- |
| Separate source/build instructions from user downloads | [HandBrake](https://github.com/HandBrake/HandBrake/blob/master/README.markdown), [OBS](https://github.com/obsproject/obs-studio/blob/master/README.rst) | The site links to source and build instructions, not a nonexistent installer. |
| Show experimental status separately | [Mixxx](https://github.com/mixxxdj/mixxx/blob/main/README.md), [Pencil2D](https://github.com/pencil2d/pencil) | Each OS has its own verification status on the same page. |
| One transparent square icon master with OS-specific outputs | [Tauri app-icon guide](https://v2.tauri.app/develop/icons/) | One custom SVG generates ICO, ICNS and PNG. The icon has no small text. |
| Keep OS prerequisites distinct from product compatibility | [Zed development guides](https://github.com/zed-industries/zed/tree/main/docs/src/development), [OBS Flatpak manifest](https://github.com/flathub/com.obsproject.Studio) | Native build/packaging checks remain separate from the landing page. |

These are design references. No third-party website code, screenshots, icon
art, fonts, or assets were imported.
