// Skips ads in Play (tv-apps.play.tv). Injected first in <head>, so it runs
// before the app's own code. ES5: the TV's web engine can be old.
(function () {
  'use strict';
  if (window.__tvSuitePlay) return;
  window.__tvSuitePlay = true;

  // Google stitches the breaks into the stream (DAI) and the player knows
  // where they are. Live TV has no such breaks.
  function watch(player) {
    // With `snapback` the player ignores a jump during a break, and first
    // plays the last break a jump passes: skipping that one would lose where
    // the viewer wanted to go. The app switches it on for its jumps, so keep
    // it off. A new source switches it on again.
    var fixed;
    function noSnapback() {
      try {
        var dai = player.ads.dai;
        if (!dai) return;
        dai.snapback = false;
        if (fixed === dai) return;
        var snapback = Object.getOwnPropertyDescriptor(dai, 'snapback');
        Object.defineProperty(dai, 'snapback', {
          configurable: true,
          enumerable: true,
          get: snapback.get,
          set: function () {
            snapback.set.call(dai, false);
          },
        });
        fixed = dai;
      } catch (error) {}
    }

    // The breaks of this video, as [start, end]. The player forgets a break
    // that has played, and when the viewer lands in it again it reports one
    // that starts right there.
    var breaks = [];
    function breakAt(time) {
      var ads = player.ads;
      var known = [].concat(ads.scheduledAdBreaks || [], ads.currentAdBreak || []);
      known.forEach(function (adBreak) {
        var start = adBreak.timeOffset;
        var end = start + adBreak.maxDuration;
        var overlaps = breaks.some(function (other) {
          return start < other[1] && end > other[0];
        });
        if (end > start && !overlaps) breaks.push([start, end]);
      });
      // Not the very end: a jump there may come out a hair before it.
      return breaks.filter(function (other) {
        return time >= other[0] && time < other[1] - 0.1;
      })[0];
    }

    player.addEventListener('sourcechange', function () {
      breaks = [];
    });
    player.addEventListener('loadedmetadata', noSnapback);

    // Playing into a break. `timeupdate` comes some 4 times a second, and the
    // player's `adbreakbegin` is seconds late when a break plays again.
    var from = 0;
    player.addEventListener('timeupdate', function () {
      try {
        from = player.currentTime;
        var adBreak = breakAt(from);
        if (adBreak) player.currentTime = adBreak[1];
      } catch (error) {}
    });

    // Jumping into a break. Back from just after it goes to before it, by what
    // is left of the jump. `seeking` comes before any `timeupdate` there.
    player.addEventListener('seeking', function () {
      try {
        var time = player.currentTime;
        var adBreak = breakAt(time);
        if (!adBreak) return;
        var before = adBreak[0] - (adBreak[1] - time);
        player.currentTime = time < from && before > 0 ? before : adBreak[1];
      } catch (error) {}
    });
  }

  // The app loads THEOplayer when the first video starts and makes a player
  // per video. The library's own properties are read-only, so the app gets an
  // object on top of it.
  var library;
  Object.defineProperty(window, 'THEOplayer', {
    configurable: true,
    enumerable: true,
    get: function () {
      return library;
    },
    set: function (value) {
      library = value;
      try {
        var Player = value.ChromelessPlayer;
        var Watched = function (element, configuration) {
          var player = new Player(element, configuration);
          try {
            watch(player);
          } catch (error) {}
          return player;
        };
        Watched.prototype = Player.prototype;
        library = Object.create(value, { ChromelessPlayer: { value: Watched } });
      } catch (error) {}
    },
  });
})();
