# Third-party notices

Canticle is licensed under the GPL-3.0 (see `LICENSE`). Release builds (the macOS app made with
`cargo run -p xtask -- bundle|dmg|pkg`, and the Linux and Windows packages built in CI) also
include the following third-party software.

## Syphon framework

`Canticle.app/Contents/Frameworks/Syphon.framework` is built from the open-source
[Syphon framework](https://github.com/Syphon/Syphon-Framework) at commit
`f4761677a45b8034a3c2069ec0f3d2553da81fba` (see `SYPHON_COMMIT` in `xtask/src/main.rs`),
unmodified. Canticle uses it to publish the lyrics layer as a Syphon source. Its license
is also shipped as `Contents/Resources/Syphon.LICENSE`.

```
Syphon Framework License:

Copyright 2010 bangnoise (Tom Butterworth) & vade (Anton Marini).
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

* Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

* Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.

* Neither the name of the Syphon Project nor the names of its contributors
may be used to endorse or promote products derived from this software
without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDERS BE LIABLE FOR ANY
DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND
ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## FFmpeg

Linux and Windows release builds ship static `ffmpeg` and `ffprobe` executables, taken unmodified from
[eugeneware/ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) release `b6.1.1`
and checked against the SHA-256 sums pinned in `xtask/src/main.rs` (`FFMPEG_HOSTS`).
Canticle runs them as separate programs for video backgrounds and motion loops.

| Package | Where | Build | License |
|---|---|---|---|
| macOS `.app` / `.dmg` / `.pkg` | Installed separately on `PATH` | Not bundled; the prior static asset was non-redistributable | — |
| Linux `.tar.gz` / `.AppImage` | next to `canticle` (`usr/bin` in the AppImage) | FFmpeg 7.0.2 ([johnvansickle.com](https://johnvansickle.com/ffmpeg/)) | GPL v3 |
| Linux aarch64 `.tar.gz` / `.AppImage` | next to `canticle` (`usr/bin` in the AppImage) | FFmpeg 7.0.2 ([johnvansickle.com](https://johnvansickle.com/ffmpeg/)) | GPL v3 |
| Windows `.zip` | next to `Canticle.exe` (`ffmpeg.exe`, `ffprobe.exe`) | FFmpeg 6.1.1 "essentials" ([gyan.dev](https://www.gyan.dev/ffmpeg/builds/)) | GPL v3 |

Each Linux and Windows package carries the build's license as `FFmpeg.LICENSE` and its build
notes as `FFmpeg.README` next to the executables.

FFmpeg is free software; these builds are licensed under the GNU General Public License
and come with no warranty. Canticle is GPL-3.0, so the combination is distributed under
the GPL.

### Corresponding source

- FFmpeg itself: [ffmpeg.org/releases](https://ffmpeg.org/releases/) has the exact release
  tarballs (`ffmpeg-7.0.2.tar.xz`, `ffmpeg-6.1.1.tar.xz`); the Windows
  build names its commit, [`e38092ef93`](https://github.com/FFmpeg/FFmpeg/commit/e38092ef93).
- Build scripts and the third-party libraries linked into each build (x264, x265, libvpx,
  libaom, ...; versions listed in `FFmpeg.README`): from the builders, at
  [johnvansickle.com/ffmpeg](https://johnvansickle.com/ffmpeg/) (Linux),
  [gyan.dev/ffmpeg/builds](https://www.gyan.dev/ffmpeg/builds/) (Windows) and
  [eugeneware/ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) (the pinned GPL assets).
- **Written offer:** for at least three years after we last distribute a Canticle release
  containing these binaries, we will give anyone a copy of the complete corresponding
  source code for them, on a medium customarily used for software interchange or by
  download, for no more than our cost of providing it. Ask by opening an issue at
  [github.com/grepcoffee/Canticle/issues](https://github.com/grepcoffee/Canticle/issues)
  and naming the Canticle version and platform.

## Noto fonts (chord-chart PDFs)

`crates/canticle-app/assets/fonts/NotoSans*-Regular.ttf` are the unhinted Noto Sans,
Noto Sans Malayalam, Devanagari, Tamil, Telugu, Kannada, Bengali, Gujarati and Gurmukhi
fonts from [notofonts](https://github.com/notofonts/notofonts.github.io), unmodified.
They are compiled into the app and embedded in chord-chart PDFs so songs in those
scripts print correctly. They are licensed under the SIL Open Font License 1.1, which
allows bundling and embedding them with GPL software; the license and copyright lines
are in `crates/canticle-app/assets/fonts/Noto-OFL.txt`.

## TransliterationKit (lyrics in English letters)

The display spellings and the Tamil table in `crates/canticle-model/src/english_letters.rs`
are ported from [TransliterationKit](https://github.com/kevinissac/TransliterationKit)
v1.0.1, with changes, by way of the copy in WorshipBeam Desktop.

Two Malayalam spelling rules (old-style chillu letters, and "nta" typed with a chillu n)
are adapted from `src/js/columns.js` of
[WorshipBeam Desktop](https://github.com/WorshipBeam/worshipbeam-desktop),
Copyright (C) 2026 WorshipBeam, licensed under the GNU General Public License, version 3,
the same license as Canticle (full text in `LICENSE`). The WorshipBeam name and logo are
not used.

TransliterationKit's MIT License:

```
MIT License

Copyright (c) 2026 Kevin Issac

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Verse splitting (ported source)

`crates/canticle-model/src/verse_split.rs` is ported and modified from `src/js/verse-split.js`
in [worshipbeam-desktop](https://github.com/WorshipBeam/worshipbeam-desktop).
Copyright (C) 2026 WorshipBeam. It is licensed under the GNU General Public License v3.0, the
same license as Canticle (see `LICENSE`).
