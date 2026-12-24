# Attribution

Every asset bundled in this repository (images, icons, fonts, data files) is listed here with its
author, source and licence. `cargo xtask assets` fails if a file under `assets/`, `docs/brand/` or
`docs/images/` is missing from this list.

FigCraft's user-interface icons are drawn in code (`crates/ui-egui/src/icons.rs`): original work,
MIT OR Apache-2.0. The optional libraries below are for use in documents.

## Assets in this repository

| Path | Author | Source | Licence | Notes |
|---|---|---|---|---|
| `assets/app-icon/` (all files: `figcraft.svg`, `figcraft-small.svg`, `figcraft-*.png`, `figcraft.ico`, `hicolor/`) | The project owner (engraving-style drawing, vectorised) | Original work, see [`assets/app-icon/README.md`](assets/app-icon/README.md); derived files rendered by `cargo xtask icon` | MIT OR Apache-2.0, [`assets/app-icon/LICENSE.txt`](assets/app-icon/LICENSE.txt) | FigCraft app icon (chameleon) |
| `docs/brand/artcraft-logo.svg`, `docs/brand/artcraft-logo.png`, `docs/brand/artcraft-logo-white.svg`, `docs/brand/artcraft-logo-white.png`, `docs/brand/artcraft-mark.svg`, `docs/brand/artcraft-mark.png`, `docs/brand/artcraft-mark-black.svg`, `docs/brand/artcraft-mark-black.png` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms (`docs/brand/LICENSE-brand.txt`), not open source | Trademarks; unmodified use within FigCraft only |
| `docs/images/` (all screenshots and exports: `shot-*.png`, `art-*.png`) | FigCraft contributors | Screenshots of FigCraft showing synthetic demo documents made in FigCraft, and PNG exports of those documents by FigCraft's renderer | MIT OR Apache-2.0 | No third-party artwork |
| `docs/images/download-studio.svg` | FigCraft Studio contributors | Original vector download button for this repository | MIT OR Apache-2.0 | Uses system fonts |
| `assets/libraries/` (`ui-kit.json`, `ui-kit.figcraft`) | FigCraft contributors | Original work: the built-in UI kit library, made in FigCraft by running the command script `ui-kit.json` with `figcraft-cli run` (see [`assets/libraries/README.md`](assets/libraries/README.md)); invented copy, shapes and colours, no images, no embedded fonts, no third-party kit | MIT OR Apache-2.0 | Text names Inter (OFL, from craft-fonts or the system); the font itself is not embedded |
| `examples/*.figcraft` | FigCraft contributors | Synthetic demo documents built through FigCraft's command API; invented copy, shapes and vectors drawn from scratch, no images or embedded fonts | MIT OR Apache-2.0 | Text uses Inter (OFL, from craft-fonts or the system); no third-party artwork |

## Icon libraries downloaded on request

| Path | Author | Source | Licence | Notes |
|---|---|---|---|---|
| `FigCraft/Icons/hugeicons/` (app data) | Hugeicons | [Hugeicons Free, Stroke Rounded](https://github.com/hugeicons/hugeicons/tree/main/packages/core-free-icons), [@hugeicons/core-free-icons 4.5.0](https://registry.npmjs.org/@hugeicons/core-free-icons/-/core-free-icons-4.5.0.tgz) | MIT, copyright (c) 2025 Hugeicons, full text in `NOTICE` | On request, FigCraft verifies the archive, converts the icon data to SVG and keeps `LICENSE.md` as `LICENSE` beside the icons. No icons are bundled. |
| `crates/engine/src/icons_tests.rs` (`MARK`) | FigCraft contributors | Original synthetic path and circle in the package's data format, packed by `tgz` in the test | MIT OR Apache-2.0 | No third-party geometry |

## Fonts (build input, not in this repository)

Release builds embed fonts from the optional craft-fonts build input
([storytold/craft-fonts](https://github.com/storytold/craft-fonts), `CRAFT_FONTS_DIR`). Its own
`ATTRIBUTION.md` and licence files are authoritative; the packages ship each font's licence.

| Family | Licence | Upstream |
|---|---|---|
| Figtree (the interface font) | SIL Open Font License 1.1 | https://github.com/erikdkennedy/figtree |
| Inter | SIL Open Font License 1.1 | https://github.com/rsms/inter |
| Archivo | SIL Open Font License 1.1 | [Google Fonts / Archivo](https://github.com/google/fonts/tree/6c70c829f09ea345d3590406693220ea35c6553f/ofl/archivo) |
| Roboto, Montserrat, Lato, Open Sans, Poppins, Nunito Sans, Merriweather, Playfair Display, Carlito, Caladea | SIL Open Font License 1.1 | Google Fonts / upstream repositories (see craft-fonts) |
| Liberation Sans, Serif, Mono | SIL Open Font License 1.1 | https://github.com/liberationfonts |
| BIZ UDPGothic, BIZ UDMincho, Shippori Mincho, Noto Sans Arabic, Noto Sans Georgian | SIL Open Font License 1.1 | Google Fonts (see craft-fonts) |
| Noto Sans Thai, Lao, Hebrew, Devanagari, Bengali, Gurmukhi, Gujarati, Oriya, Tamil, Telugu, Kannada, Malayalam (script fallbacks) | SIL Open Font License 1.1 | Google Fonts / notofonts (see craft-fonts) |

The central catalog also contains Adobe-authored Source Sans 3 and Source Serif 4.
FigCraft filters both families from every build in accordance with its asset policy.

egui's default fonts (compiled into the `egui`/`epaint` crates) keep their own licences (OFL / Apache-2.0 / Ubuntu Font Licence); see those crates.

## FreeBSD package dependencies (not bundled)

The FreeBSD `.pkg` declares these system packages as dependencies in
[`packaging/freebsd/runtime-deps`](packaging/freebsd/runtime-deps). `pkg` installs them from the
FreeBSD package repository; no file of theirs is in this repository or in the package. Licences
are as the FreeBSD ports declare them.

| Package | Licence | FreeBSD port | Use |
|---|---|---|---|
| `fontconfig` | MIT | `x11-fonts/fontconfig` | System font lookup (fontique) |
| `libX11`, `libXcursor`, `libXi` | MIT | `x11/libX11`, `x11/libXcursor`, `x11/libXi` | X11 windowing and input (winit) |
| `libxkbcommon` | MIT | `x11/libxkbcommon` | Keyboard layouts (winit) |
| `wayland` | MIT | `graphics/wayland` | Wayland windowing (winit) |
| `vulkan-loader` | Apache-2.0 | `graphics/vulkan-loader` | Vulkan rendering (wgpu) |
| `libglvnd` | MIT AND Apache-2.0 | `graphics/libglvnd` | `libEGL.so.1` and `libGL.so.1` for the OpenGL fallback |
| `mesa-libs`, `mesa-dri` | MIT | `graphics/mesa-libs`, `graphics/mesa-dri` | EGL implementation and GPU drivers |

## egui dependency font icons

| Asset | Author | Source | Licence | Use |
|---|---|---|---|---|
| `epaint_default_fonts::EGUI_ICONS`, `epaint_default_fonts::EMOJI_ICON` (dependency font inputs) | John Slegers | [egui 6d518fc7](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [emoji-icon-font](https://github.com/jslegers/emoji-icon-font) | MIT (Copyright (c) 2014 John Slegers; full upstream text in `NOTICE`) | egui-icons.ttf is the five-glyph subset, included by default_fonts independently of monochrome_emoji_fonts; emoji-icon-font.ttf is the full monochrome fallback. Dependency assets unmodified here; no font file copied into this repository. |

## Arabic interface catalog

| Path | Contributor | Source | Licence | Review |
|---|---|---|---|---|
| `crates/ui-egui/locales/ar.toml` | @hussain-hz with OpenAI Codex (AI-assisted) | Original Arabic wording from FigCraft's English catalog and engine command labels; no proprietary localisation consulted | MIT OR Apache-2.0 | Draft; native-speaker review and maintainer approval pending |

## FigCraft Studio imagery

Original FigCraft Studio interface compositions, guides, diagrams and templates in apps/figcraft/preview/studio16/designs and studio16.py are MIT OR Apache-2.0. Photographs appearing in these compositions retain the following individual terms, also applicable to image fills, previews and project exports. Include credit and licence with reuse. Adapted CC BY-SA images remain under the same terms.

**summit.jpg** — [Wooden walkway leading to a hut with straw roof in front of karst mountains with mist, at sunrise, Vang Vieng, Laos](https://commons.wikimedia.org/wiki/File:Wooden_walkway_leading_to_a_hut_with_straw_roof_in_front_of_karst_mountains_with_mist,_at_sunrise,_Vang_Vieng,_Laos.jpg) by Basile Morin. Commons revision 1304435576, file version 2020-08-21. [CC-BY-SA-4.0](https://creativecommons.org/licenses/by-sa/4.0/). Resized to 1600 pixels wide, recompressed and metadata removed.

**suite.jpg** — [DSC_8562: A luxurious bedroom opens onto a private deck with lounge chairs overlooking a serene pool and ornate fountain, blending elegant indoor decor with tranquil outdoor scenery.](https://www.flickr.com/photos/pattayapatrol/54298416058/) by Pattaya Patrol. Flickr photo 54298416058, published 2025-01-31. [CC-BY-SA-4.0](https://creativecommons.org/licenses/by-sa/4.0/). Downloaded 1024-pixel source rendition, recompressed and metadata removed.

**villa.jpg** — [Koh Samui Luxury Villa Interior](https://commons.wikimedia.org/wiki/File:Koh_Samui_Luxury_Villa_Interior.jpg) by ChrisWDD. Commons revision 707066069, file version 2016-04-28. [CC-BY-SA-4.0](https://creativecommons.org/licenses/by-sa/4.0/). Cropped to focus on terrace, recompressed and metadata removed.

**workspace.jpg** — [Modern Coworking Space – Productivity in Motion](https://commons.wikimedia.org/wiki/File:Modern_Coworking_Space_%E2%80%93_Productivity_in_Motion.jpg) by Thesocialtalks. Commons revision 1173803186, file version 2025-05-25. [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/). Cropped date stamp from bottom, recompressed and metadata removed.

**team.jpg** — [Double seminar room setup](https://www.eso.org/public/images/KH9A1502-CC/) by ESO/M.Zamani. Image KH9A1502-CC, 2018-06-13 screensize JPEG. [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/). Source screensize rendition, metadata removed with lossless JPEG transcoding. Display the full credit ESO/M.Zamani clearly alongside the image or in a prominent asset credits panel. ESO usage policy https://www.eso.org/public/outreach/copyright/.

**safety.jpg** — [A culture of safety [Image 14 of 22]](https://www.dvidshub.net/image/6682713/culture-safety) by Michel Sauret, U.S. Army Corps of Engineers Pittsburgh District, via DVIDS. Photo ID 6682713, 2021-06-08, 1000-pixel rendition. [LicenseRef-Public-Domain](https://www.dvidshub.net/about/copyright). Recompressed and metadata removed. The appearance of U.S. Department of Defense (DoD) visual information does not imply or constitute DoD endorsement.

**product.jpg** — [Glass perfume bottle](https://www.metmuseum.org/art/collection/search/245259) by The Metropolitan Museum of Art. Open Access object 245259, image DP121448, Gift of Henry G. Marquand, 1881. [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/). Downloaded web-large rendition, recompressed and metadata removed.

### Studio project fonts

The app, offline renderer and exported projects use the same unmodified files. Licence texts accompany each typeface under studio16/fonts.

- [NotoSansThai.ttf](https://github.com/storytold/craft-fonts/blob/24784f1552471dad877558495d2f3acfc50430c5/fonts/noto-sans-thai/NotoSansThai.ttf) — Copyright 2022 The Noto Project Authors (https://github.com/notofonts/thai). OFL-1.1. SHA256 5a1c559bb539583c8a1fd99d1c5b9491e5e14478c9cd2bd0970d5c3096cc9ef8
- [NotoSerifThai.ttf](https://github.com/google/fonts/blob/main/ofl/notoserifthai/NotoSerifThai%5Bwdth,wght%5D.ttf) — Copyright 2022 The Noto Project Authors (https://github.com/notofonts/thai). OFL-1.1. SHA256 34a7ad11647c845303aabdde639059806c56b84719e5d2ceb28eb038711bdf53
- [Sarabun.ttf](https://github.com/google/fonts/blob/main/ofl/sarabun/Sarabun-Regular.ttf) — Copyright 2018 The Sarabun Project Authors (https://github.com/cadsondemak/Sarabun). OFL-1.1. SHA256 226d4f368fbc0457990ddef2692679badfd2c1a4e89e5ac4d43c10ba7743b2f1

### Studio import example

The Field Notes files in `examples/migration/` are synthetic examples authored for this repository. The screenshots in `docs/images/shot-studio-*.png` show that example during import, editing and prototype playback in Studio.

An external compatibility check used the [USWDS Design Kit Beta](https://github.com/uswds/uswds-for-designers/blob/d607f4d1c14e19f8ed1df2283b9f9290c0853f0b/figma/uswds-design-kit-beta.fig) from the U.S. Web Design System project ([license and exceptions](https://github.com/uswds/uswds-for-designers/blob/d607f4d1c14e19f8ed1df2283b9f9290c0853f0b/LICENSE.md)). SHA-256 `df1c5bfdc6df46e93a2348f529788cba66083d22725198325b2dac352e64bdc8`. That archive and its contents are not distributed here.
