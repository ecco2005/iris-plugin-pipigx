'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const crypto = require('node:crypto');

const wasmPath = process.argv[2] || 'target/wasm32-unknown-unknown/release/iris_plugin_pipigx.wasm';
const wasmBytes = fs.readFileSync(wasmPath);
let instance;
let memory;
let nextId = 1000n;
const blobs = new Map();
const closedBlobs = new Map();
const submittedTasks = [];

function viewBytes(ptr, len) {
  return Buffer.from(new Uint8Array(memory.buffer, ptr, len));
}
function addBlob(bytes) {
  const id = (++nextId).toString();
  blobs.set(id, Buffer.from(bytes));
  return id;
}

const imports = {
  iris_v2: {
    host_blob_new(ptr, len) {
      const id = addBlob(viewBytes(ptr, len));
      return BigInt(id);
    },
    host_blob_len(handle) {
      const data = blobs.get(BigInt(handle).toString());
      return data ? BigInt(data.length) : -7n;
    },
    host_blob_read(handle, offset, dst, cap) {
      const data = blobs.get(BigInt(handle).toString());
      if (!data) return -7n;
      const start = Number(offset);
      const count = Math.min(Number(cap), Math.max(0, data.length - start));
      new Uint8Array(memory.buffer, dst, count).set(data.subarray(start, start + count));
      return BigInt(count);
    },
    host_clock(kind) {
      // Iris ABI kind=0 is Unix milliseconds; kind=1 is monotonic milliseconds.
      return kind === 0 ? 1_798_500_000_000n : 123_456n;
    },
    host_close(handle) {
      const key = BigInt(handle).toString();
      const data = blobs.get(key);
      if (data) closedBlobs.set(key, Buffer.from(data));
      blobs.delete(key);
      return 0;
    },
    host_random(dst, len) {
      crypto.randomFillSync(new Uint8Array(memory.buffer, dst, len));
      return 0;
    },
    host_submit(ptr, len) {
      const task = JSON.parse(viewBytes(ptr, len).toString('utf8'));
      const id = (++nextId).toString();
      submittedTasks.push({ id, task });
      return BigInt(id);
    },
  },
};

function callEvent(event, label) {
  const input = Buffer.from(JSON.stringify(event), 'utf8');
  const inputPtr = instance.exports.iris_alloc(input.length);
  new Uint8Array(memory.buffer, inputPtr, input.length).set(input);
  const packed = instance.exports.iris_on_event(inputPtr, input.length);
  const packedU64 = BigInt.asUintN(64, packed);
  const outputPtr = Number((packedU64 >> 32n) & 0xffff_ffffn);
  const outputLen = Number(packedU64 & 0xffff_ffffn);
  let output = Buffer.alloc(0);
  if (outputPtr !== 0 && outputLen !== 0) {
    output = Buffer.from(viewBytes(outputPtr, outputLen));
  }
  if (outputPtr !== 0 && outputLen !== 0) {
    instance.exports.iris_dealloc(outputPtr, outputLen);
  }
  instance.exports.iris_dealloc(inputPtr, input.length);
  assert.ok(output.length > 0, label + ': callback returned no ABI reply');
  const reply = JSON.parse(output.toString('utf8'));
  assert.ok(reply && (Array.isArray(reply.ok) || reply.error), label + ': malformed callback reply');
  if (reply.error) throw new Error(label + ': plugin returned ' + JSON.stringify(reply.error));
  return reply.ok;
}

const generation = { media: '0', seek: '0', context: '0' };
function windowEvent(body) {
  return { event: 'window', window: '42', generation, body };
}
function latestTask(predicate, description) {
  for (let i = submittedTasks.length - 1; i >= 0; i--) {
    if (predicate(submittedTasks[i].task)) return submittedTasks[i];
  }
  throw new Error('Missing submitted task: ' + description);
}
function completeHttpStart(operationId, url, streamHandle, label) {
  const before = submittedTasks.length;
  callEvent(windowEvent({
    event: 'completed',
    operation_id: operationId,
    generation,
    result: { ok: {
      state: 'response',
      stream_handle: String(streamHandle),
      status: 200,
      url,
      headers: [],
      written: null,
    } },
  }), label);
  const row = submittedTasks.slice(before).find(x => x.task.operation === 'http_read');
  assert.ok(row, label + ': plugin did not submit HttpRead');
  return row;
}
function completeRead(operationId, streamHandle, body, label) {
  const blobId = addBlob(body);
  return callEvent(windowEvent({
    event: 'completed',
    operation_id: operationId,
    generation,
    result: { ok: { eof: true, text: false, blob: blobId } },
  }), label);
}

async function main() {
  const loaded = await WebAssembly.instantiate(wasmBytes, imports);
  instance = loaded.instance;
  memory = instance.exports.memory;
  assert.equal(instance.exports.iris_abi_version(), 2);

  const init = callEvent({
    event: 'init', protocol: 2, abi: 2, api_version: '0.0.9', host_version: '0.0.67',
    role: 'control', generation, capabilities: ['media_source', 'url_resolver', 'net_http', 'ui_modal', 'notifications'], snapshot: null,
  }, 'Init');
  assert.equal(init.length, 0);

  const browse = callEvent(windowEvent({
    event: 'source_browse', request_id: '100', source_id: 'recommend',
    folder_id: null, page: null, query: null, filters: {},
  }), 'SourceBrowse');
  assert.equal(browse.length, 0);

  // The plugin first checks the Iris credential vault; an empty result falls back to guest.
  const secretRead = latestTask(
    task => task.operation === 'secret_read' && task.key === 'pipigx-account',
    'stored Pipi account SecretRead',
  );
  callEvent(windowEvent({
    event: 'completed', operation_id: secretRead.id, generation,
    result: { ok: { store_value: null, revision: null } },
  }), 'EmptyAccountSecretReadCompleted');

  const guestStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/account/register_guest'),
    'guest registration HttpStart',
  );
  assert.equal(guestStart.task.method, 'POST');
  const guestRead = completeHttpStart(guestStart.id, guestStart.task.url, 9001, 'GuestHttpStartCompleted');
  const guestBody = Buffer.from(JSON.stringify({ ret: 1, mid: 123456, token: 'guest-token', pw: 'guest-pw' }));
  completeRead(guestRead.id, 9001, guestBody, 'GuestBodyCompleted');

  const feedStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/index/recommend'),
    'recommendation HttpStart',
  );
  assert.equal(feedStart.task.method, 'POST');
  const feedRead = completeHttpStart(feedStart.id, feedStart.task.url, 9002, 'FeedHttpStartCompleted');
  const feedBody = Buffer.from(JSON.stringify({
    ret: 1,
    data: { list: [
      {
        id: 123,
        content: '测试视频',
        member: { name: '皮友' },
        imgs: [{ id: 9001, video: 1 }],
        videos: { '9001': { url: 'https://video03.szsttkj.com/video/test.mp4' } },
      },
      {
        id: 124,
        content: '测试图片',
        member: { name: '皮友B' },
        imgs: [{ id: 9002, video: 0, url: 'https://file.ippzone.com/img/view/id/9002.jpg' }],
      },
    ] },
  }));
  const blobId = addBlob(feedBody);
  const pageCommands = callEvent(windowEvent({
    event: 'completed', operation_id: feedRead.id, generation,
    result: { ok: { eof: true, text: false, blob: blobId } },
  }), 'FeedBodyCompleted');

  assert.equal(pageCommands.length, 1);
  assert.equal(pageCommands[0].command, 'provide_source_page');
  const page = pageCommands[0].page;
  assert.equal(page.source_id, 'recommend');
  assert.equal(page.entries.length, 5);
  assert.equal(page.entries[0].kind, 'folder');
  assert.equal(page.entries[0].id, '__refresh_recommendations__');
  assert.match(page.entries[0].name, /刷新推荐/);
  assert.deepEqual(page.entries[0].actions, [
    { id: 'refresh_recommendations', label: '刷新推荐', icon: 'refresh' },
    { id: 'manage_pipigx_account', label: '登录 / 切换皮皮账号', icon: 'info' },
  ]);
  assert.match(page.entries[0].subtitle, /悬停本行可登录皮皮账号/);
  assert.equal(page.entries[1].kind, 'video');
  assert.deepEqual(page.entries[1].actions, [
    { id: 'share_video_url', label: '复制视频直链', icon: 'share' },
    { id: 'share_post_url', label: '复制原帖链接', icon: 'link' },
  ]);
  assert.equal(page.entries[2].id, 'comments:123');
  assert.equal(page.entries[3].kind, 'photo');
  assert.equal(page.entries[4].id, 'comments:124');
  assert.equal(page.entries[4].kind, 'folder');
  assert.equal(page.filters.length, 2);
  assert.equal(page.filters[0].id, 'pipi_tab');
  assert.deepEqual(page.filters[0].options.map(option => option.label),
    ['关注', '推荐', '图文', '视频', '直播', '皮友拍', '播单']);
  assert.equal(page.filters[0].selected, '推荐');
  assert.equal(page.filters[1].id, 'pipi_personal');
  assert.deepEqual(page.filters[1].options.map(option => option.value),
    ['likes', 'favorites', 'history', 'mark_eye']);
  assert.deepEqual(page.filters[1].options.map(option => option.label),
    ['我的点赞', '我的收藏', '浏览历史', '插眼']);
  assert.equal(page.filters[1].selected, null);
  assert.equal(page.next_page, 'down:1');

  // The account action is a second button on the always-present refresh row.
  const accountOpen = callEvent(windowEvent({
    event: 'source_entry_action', source_id: 'recommend', folder_id: null,
    entry_id: '__refresh_recommendations__', action_id: 'manage_pipigx_account',
  }), 'OpenPipiAccountModal');
  assert.equal(accountOpen.length, 1);
  assert.equal(accountOpen[0].command, 'open_modal');
  const accountWidgets = accountOpen[0].modal.widgets;
  const phoneWidget = accountWidgets.find(w => w.kind === 'input' && w.id === 'phone');
  const passwordWidget = accountWidgets.find(w => w.kind === 'input' && w.id === 'password');
  assert.ok(phoneWidget, 'phone input is present');
  assert.ok(passwordWidget && passwordWidget.secret, 'password input is masked');
  assert.ok(accountWidgets.some(w => w.kind === 'select' && w.id === 'region_code'));
  assert.ok(accountWidgets.some(w =>
    w.kind === 'label' && w.text.includes('短信验证码登录暂未开放')
  ), 'SMS login limitation is plainly disclosed in the account modal');

  // The native AccountService login JSON is encrypted by the shared OkHttp
  // interceptor before transport. The unit tests separately verify the clear
  // phone / MD5-prefix / region / loginfrom / loginto payload.
  callEvent(windowEvent({
    event: 'modal_submit', id: 'pipigx.account',
    values: { phone: '13800138000', password: 'password', region_code: '86' },
    action: null,
  }), 'SubmitPipiAccountLogin');
  const loginStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/account/login'),
    'Pipi password login HttpStart',
  );
  const loginBody = closedBlobs.get(String(loginStart.task.body_handle));
  assert.ok(loginBody, 'encrypted login body blob is captured by test host');
  assert.ok(loginBody.length >= 32 && loginBody.length % 16 === 0,
    'native AES-CBC login frame is block aligned');
  assert.ok(!loginBody.toString('utf8').includes('13800138000'),
    'phone and password digest are not sent as plaintext');
  assert.ok(new RegExp('/account/login\\?sign=v2-[0-9a-f]{32}$').test(loginStart.task.url),
    'password login URL carries the native request signature');
  const loginHeaders = Object.fromEntries(loginStart.task.headers);
  assert.equal(loginHeaders['Content-Type'], 'application/xcp');
  assert.equal(loginHeaders['Request-Type'], 'text/json');
  assert.equal(loginHeaders['X-Xc-Agent'], 'av=2.99.425,dt=0');
  assert.ok(loginHeaders['X-Xc-Proto-Req'].startsWith('cat-'));
  assert.equal(loginHeaders.ZYP, 'mid=123456');
  assert.equal(loginHeaders['Accept-Encoding'], 'identity');
  assert.ok(loginHeaders['User-Agent'].startsWith('okhttp/3.12.2 Zuiyou_lite/'));
  assert.ok(!('Origin' in loginHeaders) && !('Referer' in loginHeaders),
    'native password login does not send browser-only origin/referer headers');

  const loginRead = completeHttpStart(loginStart.id, loginStart.task.url, 9003, 'PipiLoginHttpStartCompleted');
  const loginCommands = completeRead(
    loginRead.id, 9003,
    Buffer.from(JSON.stringify({ ret: 1, mid: 987654, token: 'personal-token', passwd: 'server-pass' })),
    'PipiLoginBodyCompleted',
  );
  assert.ok(loginCommands.some(command => command.command === 'close_modal' && command.id === 'pipigx.account'));
  assert.ok(loginCommands.some(command => command.command === 'show_toast'));
  assert.ok(loginCommands.some(command => command.command === 'refresh_source' && command.source_id === 'recommend'));
  const savedAccount = submittedTasks.find(x =>
    x.task.operation === 'secret_write' && x.task.key === 'pipigx-account'
  );
  assert.ok(savedAccount, 'successful login writes account credentials to Iris vault');
  assert.deepEqual(JSON.parse(savedAccount.task.value), { mid: 987654, token: 'personal-token' });
  assert.ok(accountOpen[0].modal.title.includes('皮皮搞笑账号'));

  // Logged-in recommendation requests use the personal mid in the host request header.
  callEvent(windowEvent({
    event: 'source_browse', request_id: '103', source_id: 'recommend',
    folder_id: null, page: null, query: null, filters: {},
  }), 'BrowseWithPipiAccount');
  const personalFeedStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/index/recommend'),
    'personalized recommendation HttpStart',
  );
  assert.ok(personalFeedStart.task.headers.some(pair => pair[0] === 'ZYP' && pair[1] === 'mid=987654'));

  // Reopening the recommendation root must automatically create another
  // recommendation request without requiring the visible refresh action.
  const reopenCommands = callEvent(windowEvent({
    event: 'source_browse', request_id: '101', source_id: 'recommend',
    folder_id: null, page: null, query: null, filters: {},
  }), 'ReopenRecommendationBrowse');
  assert.equal(reopenCommands.length, 0);
  const reopenedFeedStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/index/recommend'),
    'fresh recommendation HttpStart after reopening the root',
  );
  assert.notEqual(reopenedFeedStart.id, feedStart.id);

  // Hiding and reopening Iris' Browse sidebar must refresh the currently active Pipi source.
  callEvent({ event: 'workspace_changed', locale: 'zh-CN', theme_mode: 'dark',
    active_theme_id: 'graphite', fullscreen: false, always_on_top: false,
    sidebar_open: false, sidebar_mode: 'browse' }, 'BrowseSidebarClosed');
  const sidebarReopen = callEvent({ event: 'workspace_changed', locale: 'zh-CN', theme_mode: 'dark',
    active_theme_id: 'graphite', fullscreen: false, always_on_top: false,
    sidebar_open: true, sidebar_mode: 'browse' }, 'BrowseSidebarReopened');
  assert.deepEqual(sidebarReopen, [{ command: 'refresh_source', source_id: 'recommend' }]);

  const refreshCommands = callEvent(windowEvent({
    event: 'source_entry_action', source_id: 'recommend', folder_id: null,
    entry_id: '__refresh_recommendations__', action_id: 'refresh_recommendations',
  }), 'RefreshButtonClick');
  assert.deepEqual(refreshCommands, [{ command: 'refresh_source', source_id: 'recommend' }]);

  const nextBrowse = callEvent(windowEvent({
    event: 'source_browse', request_id: '102', source_id: 'recommend',
    folder_id: null, page: null, query: null, filters: {},
  }), 'FreshRecommendationBrowse');
  assert.equal(nextBrowse.length, 0);
  latestTask(
    task => task.operation === 'http_start' && task.url.includes('/index/recommend'),
    'fresh recommendation session HttpStart after refresh',
  );

  // Personal folders must route to the matching official Android endpoints.
  callEvent(windowEvent({
    event: 'source_browse', request_id: '110', source_id: 'recommend',
    folder_id: '__pipigx_my_liked_posts__', page: null, query: null, filters: {},
  }), 'BrowseLikedPosts');
  const likedPostsStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/my/likedposts'),
    'official liked-posts endpoint',
  );
  assert.equal(likedPostsStart.task.method, 'POST');
  assert.ok(likedPostsStart.task.headers.some(pair => pair[0] === 'ZYP' && pair[1] === 'mid=987654'));

  callEvent(windowEvent({
    event: 'source_browse', request_id: '111', source_id: 'recommend',
    folder_id: '__pipigx_my_favorites__', page: null, query: null, filters: {},
  }), 'BrowseFavorites');
  const favoritesStart = latestTask(
    task => task.operation === 'http_start' && task.url.includes('/favorites/post/list'),
    'current APK favorites post-list endpoint',
  );
  assert.equal(favoritesStart.task.method, 'POST');
  assert.ok(favoritesStart.task.headers.some(pair => pair[0] === 'ZYP' && pair[1] === 'mid=987654'));

  console.log('PASS: Wasm root reopen, refresh, liked posts, and current APK favorites use their expected endpoints');
}

main().catch(error => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exitCode = 1;
});
