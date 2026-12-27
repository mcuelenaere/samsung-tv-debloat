# VTM GO (`vtmgo`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`vtmgo: true` skips ad breaks in VTM GO (`P32gyYud3Y.VTMGO`). Blocking hosts
cannot do that: DPG stitches the ads into the stream itself. The app is only a
shell around `https://samsung.vtmgo.be/release/index.html`, so tv-patchd adds
a script (`src/vtmgo.js`) to that page:
- when the player reports an ad break, it calls the player's own
  `adBreak.skip()`, which seeks to the end of the break. Live TV is left
  alone: the end of a break has not been broadcast yet;
- it drops the pause ads from the play-config response.

How the script gets there is in [`crates/tv-mitm`](../../crates/tv-mitm/README.md).

`cargo test -p tweak-vtmgo` also runs the script's test, when there is a
`node`.
