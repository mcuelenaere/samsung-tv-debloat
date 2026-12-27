// node tweaks/vtmgo/tests/vtmgo.test.js
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

let now = 0;
const window = {};
const context = vm.createContext({ window, Date: { now: () => now } });
vm.runInContext(fs.readFileSync(path.join(__dirname, '../src/vtmgo.js'), 'utf8'), context);
const parse = (value) => vm.runInContext(`JSON.parse(${JSON.stringify(JSON.stringify(value))})`, context);

// play-config: pause and client-side ads go, the stitched breaks stay.
const { ads } = parse({ video: { ads: { pauseAds: [1], freewheel: {}, serverSide: { adBreaks: [1] } } } }).video;
assert.deepStrictEqual(Object.keys(ads), ['serverSide']);
assert.strictEqual(parse(null), null);
assert.strictEqual(parse({ video: 1 }).video, 1);

window.__PLAYER__ = undefined; // the app must not notice
const player = new EventTarget();
const tick = () => player.dispatchEvent(new Event('timeschange'));
Object.defineProperty(player, 'adBreak', {
  configurable: true,
  get() { throw new Error('not loaded'); },
});
window.__PLAYER__ = player;
assert.strictEqual(window.__PLAYER__, player);
tick(); // the getter throws until a video is loaded

let skips = 0;
Object.defineProperty(player, 'adBreak', { value: null, writable: true });
tick();
assert.strictEqual(skips, 0);
player.adBreak = { startsAt: 0 }; // no skip offered
tick();
player.adBreak = { startsAt: 9, skip: () => skips++ };
player.isLive = true;
tick();
assert.strictEqual(skips, 0); // live TV is left alone
player.isLive = false;
player.adBreak = { startsAt: 0, skip: () => skips++ };
tick();
now = 100;
tick();
const same = player.adBreak;
player.adBreak = null;
tick();
player.adBreak = same;
tick();
assert.strictEqual(skips, 1); // gone and back around the jump: not again
now = 9000;
player.isSeeking = true;
tick();
assert.strictEqual(skips, 1); // still jumping, however long it takes
player.isSeeking = false;
tick();
assert.strictEqual(skips, 2); // stuck: retried
player.adBreak = { startsAt: 60, skip: () => skips++ };
player.dispatchEvent(new Event('started'));
assert.strictEqual(skips, 3); // the next break at once
console.log('ok');
