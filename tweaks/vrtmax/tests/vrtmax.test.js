// node tweaks/vrtmax/tests/vrtmax.test.js
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

class Response {
  constructor(url, value) {
    Object.assign(this, { url, value });
  }
  json() {
    return Promise.resolve(this.value);
  }
}
const context = vm.createContext({ window: {}, Response });
vm.runInContext(fs.readFileSync(path.join(__dirname, '../src/vrtmax.js'), 'utf8'), context);

const json = (url, value) => new Response(url, value).json();
const ID = 'pbs-pub-1$vid-2';
const CLIP = { eventType: 'ONBOARDING', duration: 4000 };
const SHOW = { eventType: 'STANDARD', duration: 60000 };

// What the app resumes at: the details, then the stream of that video.
async function resume(progress, content, type = 'EpisodePage') {
  const player = { progress, modes: [{ adsUrl: 'https://ads.example/', streamId: ID }] };
  await json('https://www.vrt.be/graphql', { data: { page: { __typename: type, player } } });
  await json(`https://media.example/v2/media-items/${encodeURIComponent(ID)}?token=1`, { playlist: { content } });
  assert.strictEqual(player.modes[0].adsUrl, null);
  return player.progress && !player.progress.completed ? player.progress.progressInSeconds : 0;
}

(async () => {
  const at = (seconds, completed = false) => ({ completed, progressInSeconds: seconds });
  assert.strictEqual(await resume(null, [CLIP, SHOW]), 4.1);
  assert.strictEqual(await resume(null, [{ eventType: 'PROMOTIONAL', duration: 6000 }, CLIP, SHOW]), 10.1);
  assert.strictEqual(await resume(at(2), [CLIP, SHOW]), 4.1);
  assert.strictEqual(await resume(at(30), [CLIP, SHOW]), 30); // half watched
  assert.strictEqual(await resume(at(63, true), [CLIP, SHOW]), 4.1); // watched: from the start
  assert.strictEqual(await resume(null, [SHOW, { eventType: 'MENTION', duration: 9000 }]), 0);
  assert.strictEqual(await resume(null, [{ duration: 9000 }]), 0); // a trailer
  assert.strictEqual(await resume(null, []), 0);
  // Live TV has no resume point: its progress is the programme's start.
  assert.strictEqual(await resume(at(9), [CLIP, SHOW], 'LivestreamPage'), 9);
  assert.strictEqual(await json('https://x.example/', null), null);
  assert.strictEqual(await json('https://x.example/media-items/other', { playlist: 1 }).then((v) => v.playlist), 1);
  console.log('ok');
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
