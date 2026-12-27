# Play (`play`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`play: true` skips ad breaks in Play, formerly GoPlay (`v5nL9eupWh.GoPlay`).
Blocking hosts cannot do that: Google stitches the ads into the stream itself.
The app is only a shell around `https://tv-apps.play.tv/samsung/release/`, so
tv-patchd adds a script (`src/play.js`) to that page. The player (THEOplayer)
knows where the breaks are, and the script jumps to the end of one as soon as
it starts. The breaks stay in the stream, so the app still knows how far in the
programme you are. The script also:
- lets you jump ahead over a break without the player going back to it;
- takes you to before the break when you go back from just after it. The player
  would play the end of the ads.

Live TV is left alone: its ads are part of the broadcast.

How the script gets there is in [`crates/tv-mitm`](../../crates/tv-mitm/README.md).

`cargo test -p tweak-play` also runs the script's test, when there is a
`node`.
