# VRT MAX (`vrtmax`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`vrtmax: true` skips what VRT MAX (`hREVtvPUcS.VRTNU`) plays before a
programme. The app is only a shell around `https://samsung-tv.vrt.be/`, so
tv-patchd adds a script (`src/vrtmax.js`) to that page, which edits two of the
answers the app gets:
- **Ads.** A video's details have an `adsUrl` (Google Ad Manager), on nearly
  every programme, and live TV has one of VRT's own. Without it the app asks for no ads.
- **Opening clip.** Most programmes start with a clip of 4 s (10 s for
  children), and sometimes a sponsor's. It is part of the video, so blocking
  hosts cannot remove it. The stream's section list says how long it is, and
  the script makes the end of it the video's resume point: the app then seeks
  there before it starts to play. A programme you are halfway in still resumes
  where you were.

A sponsor's mention at the end stays. When VRT changes these answers, the
script finds nothing to edit and the app plays as usual.

How the script gets there is in [`crates/tv-mitm`](../../crates/tv-mitm/README.md).

`cargo test -p tweak-vrtmax` also runs the script's test, when there is a
`node`.
