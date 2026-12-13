# Third-party notices

Canticle is licensed under the GPL-3.0 (see `LICENSE`). Release builds made with
`cargo run -p xtask -- bundle|dmg|pkg` also include the following third-party software.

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

`Contents/MacOS/ffmpeg` and `ffprobe` are static builds from
[eugeneware/ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) (release `b6.1.1`),
GPL. Their license ships as `Contents/Resources/FFmpeg.LICENSE`.

## Noto fonts (chord-chart PDFs)

`crates/canticle-app/assets/fonts/NotoSans*-Regular.ttf` are the unhinted Noto Sans,
Noto Sans Malayalam, Devanagari, Tamil, Telugu, Kannada, Bengali, Gujarati and Gurmukhi
fonts from [notofonts](https://github.com/notofonts/notofonts.github.io), unmodified.
They are compiled into the app and embedded in chord-chart PDFs so songs in those
scripts print correctly. They are licensed under the SIL Open Font License 1.1, which
allows bundling and embedding them with GPL software; the license and copyright lines
are in `crates/canticle-app/assets/fonts/Noto-OFL.txt`.
