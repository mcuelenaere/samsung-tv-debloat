// node tweaks/play/tests/play.test.js
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const window = {};
vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../src/play.js'), 'utf8'), { window });

let snapback = true;
let position = 0;
class Player extends EventTarget {
  constructor(element, configuration) {
    super();
    Object.assign(this, { element, configuration, ads: new EventTarget() });
    this.ads.dai = { get snapback() { return snapback; }, set snapback(on) { snapback = on; } };
    // THEOplayer's object is frozen; Node's EventTarget cannot be. Not
    // configurable, so overriding this throws there and here.
    Object.defineProperty(this, 'currentTime', {
      get: () => position,
      set: (time) => {
        if (this.ads.dai && snapback) return; // as it does during a break
        position = time;
        this.dispatchEvent(new Event('seeking'));
      },
    });
  }
}
// The library's exports: getters that cannot be replaced.
const library = {};
Object.defineProperty(library, 'ChromelessPlayer', { get: () => Player, enumerable: true });
Object.defineProperty(library, 'version', { get: () => '11', enumerable: true });

window.THEOplayer = undefined; // the app must not notice
window.THEOplayer = library;
assert.strictEqual(window.THEOplayer.version, '11');
const player = new window.THEOplayer.ChromelessPlayer('element', 'configuration');
assert(player instanceof Player && player instanceof window.THEOplayer.ChromelessPlayer);
assert.deepStrictEqual([player.element, player.configuration], ['element', 'configuration']);

const adBreak = (timeOffset, maxDuration) => ({ timeOffset, maxDuration });
const play = (time, reported) => {
  position = time;
  player.ads.currentAdBreak = reported;
  player.dispatchEvent(new Event('timeupdate'));
  player.ads.currentAdBreak = undefined;
};
const jump = (from, to) => {
  position = from;
  player.dispatchEvent(new Event('timeupdate'));
  player.currentTime = to;
  return position;
};
player.dispatchEvent(new Event('loadedmetadata'));
player.ads.dai.snapback = true; // the app, before a jump
assert.strictEqual(player.ads.dai.snapback, false);
snapback = true; // a new source
player.dispatchEvent(new Event('loadedmetadata'));
assert.strictEqual(snapback, false);

player.ads.scheduledAdBreaks = [adBreak(0, 30), adBreak(600, 90)];
play(0.02, player.ads.scheduledAdBreaks[0]);
assert.strictEqual(position, 30);
play(599.9);
assert.strictEqual(position, 599.9);
play(600.1);
assert.strictEqual(position, 690);

player.ads.scheduledAdBreaks = []; // played, so forgotten
play(650, adBreak(650, 90)); // back in it: not 740
assert.strictEqual(position, 690);
assert.strictEqual(jump(692, 682), 592); // 10 back over the break
assert.strictEqual(jump(590, 620), 690);
assert.strictEqual(jump(33, 23), 30); // nothing before the first break
assert.strictEqual(jump(100, 1000), 1000);
assert.strictEqual(jump(1000, 690), 690);

player.dispatchEvent(new Event('sourcechange'));
play(605, undefined);
play(605, { timeOffset: 600 }); // length unknown
assert.strictEqual(position, 605);
player.ads.dai = undefined;
player.dispatchEvent(new Event('loadedmetadata'));
assert.strictEqual(jump(605, 20), 20); // no breaks in the stream

// A player this does not know still reaches the app.
const odd = {};
window.THEOplayer = { ChromelessPlayer: function () { return odd; } };
assert.strictEqual(new window.THEOplayer.ChromelessPlayer(), odd);
console.log('ok');
