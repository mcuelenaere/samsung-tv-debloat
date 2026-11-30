# Third-party notices

This project uses or adapts code, techniques, and research from the projects
listed below. This file records their provenance and preserves their license
notices; it does not relicense upstream material. A reference here does not
imply that the project's entire source tree is included in this repository.

## Vetro

- **Project:** Vetro
- **Upstream:** https://github.com/andrearicci93/vetro
- **License:** MIT
- **Notice reference:** [`aa37060e20c988626ad8dc4df8686671b34213c6`](https://github.com/andrearicci93/vetro/commit/aa37060e20c988626ad8dc4df8686671b34213c6) (`main`, retrieved 2026-11-11)
- **Upstream license:** [`LICENSE`](https://github.com/andrearicci93/vetro/blob/aa37060e20c988626ad8dc4df8686671b34213c6/LICENSE)

Vetro's additional upstream attributions are recorded in its
[`THIRD_PARTY_NOTICES.md`](https://github.com/andrearicci93/vetro/blob/aa37060e20c988626ad8dc4df8686671b34213c6/THIRD_PARTY_NOTICES.md).
When incorporating additional Vetro components, review that file and carry
forward any notices applicable to those components.

```text
MIT License

Copyright (c) 2026 Vetro contributors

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

## Samsung TV root

- **Project:** Samsung TV root
- **Upstream:** https://github.com/chris-ritsen/samsung-tv-root
- **License:** Unlicense
- **Credit:** Chris Ritsen and the samsung-tv-root contributors
- **Notice reference:** [`3b97edf3762db7670585d73e29623dc56195bf98`](https://github.com/chris-ritsen/samsung-tv-root/commit/3b97edf3762db7670585d73e29623dc56195bf98) (v0.0.12)
- **Upstream license:** [`LICENSE`](https://github.com/chris-ritsen/samsung-tv-root/blob/3b97edf3762db7670585d73e29623dc56195bf98/LICENSE)

### Components adapted

- `rooting/payloads/fdet/FdetProbe.cs` — the QN90B/PontusM physical-memory
  payload, from `payloads/qn90b/FdetProbe.cs` (v0.0.12 reference above).
- `rooting/payloads/archive/TvArchiveRoot.cs` — the signed-archive launcher
  shim, from `payloads/common/SamsungTvArchiveRoot.cs` at
  [`d8e165e2cf49e9135e468fb77d335beb92ac599e`](https://github.com/chris-ritsen/samsung-tv-root/commit/d8e165e2cf49e9135e468fb77d335beb92ac599e)
  (v0.0.13, retrieved 2026-11-30). Modified: the launcher inherits
  stdout/stderr instead of redirecting them into `launcher.log`, so a one-shot
  root command's output reaches the host callback.
- `rooting/crates/tv-root/src/archive.rs` — the host side of that route
  (prerequisite probes, key/archive/signature generation, staging, cleanup),
  following `src/samsung_tv_root/archive_root.py` at the same reference. The
  persistent HMAC root agent is deliberately not ported; the route reuses our
  one-shot callback with a marker token instead.

```text
This is free and unencumbered software released into the public domain.

Anyone is free to copy, modify, publish, use, compile, sell, or distribute this
software, either in source code form or as a compiled binary, for any purpose,
commercial or non-commercial, and by any means.

In jurisdictions that recognize copyright laws, the author or authors of this
software dedicate any and all copyright interest in the software to the public
domain. We make this dedication for the benefit of the public at large and to
the detriment of our heirs and successors. We intend this dedication to be an
overt act of relinquishment in perpetuity of all present and future rights to
this software under copyright law.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN
ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

For more information, please refer to <https://unlicense.org>.
```
