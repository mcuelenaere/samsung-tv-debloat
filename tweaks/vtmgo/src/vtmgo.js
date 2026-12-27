// Skips ads in VTM GO (samsung.vtmgo.be). Injected first in <head>, so it
// runs before the app's own code. ES5: the TV's web engine is Chromium 85 on
// Tizen 6.5, older elsewhere.
(function () {
  'use strict';
  if (window.__tvSuiteVtmgo) return;
  window.__tvSuiteVtmgo = true;

  // Pause ads (and client-side FreeWheel ads, should DPG return to them) are
  // switched on by the play-config response. Breaks stitched into the stream
  // must keep their markers: without them they would play as programme.
  var parse = JSON.parse;
  JSON.parse = function () {
    var value = parse.apply(this, arguments);
    var ads = value && value.video && value.video.ads;
    if (ads) {
      delete ads.pauseAds;
      delete ads.freewheel;
    }
    return value;
  };

  // The player's own skip seeks to the end of the break. Live TV is left
  // alone: that end is not in the stream yet. Nothing here may
  // throw: the page reports uncaught errors, and `adBreak` throws until a
  // video is loaded. Around a jump the player reports the break again for a
  // moment, and another skip would start the jump over, without end: wait for
  // a jump to finish, and remember the break when it is gone.
  var skipped = null;
  var at = 0;
  function skip() {
    try {
      var adBreak = player.adBreak;
      if (!adBreak || player.isLive || player.isSeeking) return;
      if (typeof adBreak.skip !== 'function') return;
      var now = Date.now();
      if (skipped === adBreak.startsAt && now - at < 5000) return;
      skipped = adBreak.startsAt;
      at = now;
      adBreak.skip();
    } catch (error) {}
  }

  // The app makes one player and puts it here. Right after the player looked
  // whether it is in a break, it sends `started` (a break before the video)
  // or, whenever the time changed, `timeschange`. `adbreakstarted` comes
  // halfway that look, too early to jump.
  var player;
  Object.defineProperty(window, '__PLAYER__', {
    configurable: true,
    enumerable: true,
    get: function () {
      return player;
    },
    set: function (value) {
      player = value;
      try {
        player.addEventListener('started', skip);
        player.addEventListener('timeschange', skip);
      } catch (error) {}
    },
  });
})();
