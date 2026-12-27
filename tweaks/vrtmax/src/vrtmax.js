// Skips what VRT MAX (samsung-tv.vrt.be) plays before a programme. Injected
// first in <head>, so it runs before the app's own code. ES5: the TV's web
// engine is Chromium 85 on Tizen 6.5, older elsewhere.
(function () {
  'use strict';
  if (window.__tvSuiteVrtmax) return;
  window.__tvSuiteVrtmax = true;

  // Per stream, the resume point the app reads just before it plays.
  var resume = {};

  // The details of a video: without `adsUrl` the app asks for no ads.
  function details(player, onDemand) {
    (player.modes || []).forEach(function (mode) {
      mode.adsUrl = null;
      if (!onDemand) return;
      // Completed: the app starts at 0, as it does without a resume point.
      player.progress = player.progress || { completed: true, progressInSeconds: 0 };
      resume[mode.streamId] = player.progress;
    });
  }

  // The stream comes next. Its opening clip (and a sponsor's, if any) is part
  // of the video, as sections before the programme: resume after them. The app
  // steps back 0.1 s when it picks an audio track.
  function stream(id, sections) {
    var progress = resume[id];
    if (!progress) return;
    var start = 0;
    for (var i = 0; i < sections.length; i++) {
      if (sections[i].eventType === 'STANDARD') {
        if (start && (progress.completed || !(progress.progressInSeconds > start))) {
          progress.completed = false;
          progress.progressInSeconds = start + 0.1;
        }
        return;
      }
      start += sections[i].duration / 1000;
    }
  }

  var json = Response.prototype.json;
  Response.prototype.json = function () {
    var url = this.url;
    return json.apply(this, arguments).then(function (value) {
      try {
        var page = value.data && value.data.page;
        if (page && page.player) details(page.player, page.__typename === 'EpisodePage');
        var id = /\/media-items\/([^?]+)/.exec(url);
        if (id && value.playlist) stream(decodeURIComponent(id[1]), value.playlist.content);
      } catch (error) {}
      return value;
    });
  };
})();
