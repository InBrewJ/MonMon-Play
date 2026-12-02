// @ts-check
import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT_DIR = path.resolve(__dirname, '../..');

const PUBLIC_BANNER_PATH = path.join(ROOT_DIR, 'public/javascripts/savings-only-banner.js');
const MONMON_BANNER_PATH = path.join(ROOT_DIR, 'modules/monmon-rs/public/javascripts/savings-only-banner.js');

function createStorage(initial = {}) {
  const map = new Map(Object.entries(initial).map(([k, v]) => [k, String(v)]));
  return {
    get length() {
      return map.size;
    },
    key(idx) {
      const keys = Array.from(map.keys());
      return idx >= 0 && idx < keys.length ? keys[idx] : null;
    },
    getItem(key) {
      return map.has(String(key)) ? map.get(String(key)) : null;
    },
    setItem(key, value) {
      map.set(String(key), String(value));
    },
    removeItem(key) {
      map.delete(String(key));
    },
    clear() {
      map.clear();
    },
    _map: map,
  };
}

function createClassList(initial = []) {
  const set = new Set(initial);
  return {
    add(...names) {
      for (const n of names) set.add(n);
    },
    remove(...names) {
      for (const n of names) set.delete(n);
    },
    contains(name) {
      return set.has(name);
    },
    toggle(name, force) {
      if (force === undefined) {
        if (set.has(name)) {
          set.delete(name);
          return false;
        }
        set.add(name);
        return true;
      }
      if (force) {
        set.add(name);
        return true;
      }
      set.delete(name);
      return false;
    },
  };
}

function createBannerEnv({
  cookie = 'user_id=u1',
  pathname = '/spog',
  sessionStorageInitial = {},
  bodyClasses = [],
  onLine = true,
  isOffline = false,
  fetchImpl = null,
} = {}) {
  const sessionStorage = createStorage(sessionStorageInitial);
  const bannerEl = { id: 'monmon-living-off-savings-banner', style: { display: 'none' } };
  const runwayEl = { id: 'los-banner-runway', textContent: '' };
  const summaryEl = { id: 'los-banner-summary', textContent: '' };

  const elementsById = {
    'monmon-living-off-savings-banner': bannerEl,
    'los-banner-runway': runwayEl,
    'los-banner-summary': summaryEl,
  };

  const docListeners = new Map();
  const winListeners = new Map();

  const body = {
    classList: createClassList(bodyClasses),
  };

  const document = {
    readyState: 'complete',
    cookie,
    body,
    getElementById(id) {
      return elementsById[id] || null;
    },
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
  };

  const fetchCalls = [];
  let activeFetch =
    fetchImpl ||
    (async () => ({
      ok: true,
      status: 200,
      async json() {
        return { enabled: false, userId: 'u1' };
      },
    }));

  const windowObj = {
    document,
    sessionStorage,
    location: { pathname },
    navigator: { onLine },
    monmonIsOffline: () => Boolean(isOffline || body.classList.contains('is-offline')),
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push(fn);
    },
    fetch(url, opts) {
      fetchCalls.push({ url, opts });
      return activeFetch(url, opts);
    },
  };

  const src = fs.readFileSync(PUBLIC_BANNER_PATH, 'utf8');
  const context = vm.createContext({
    window: windowObj,
    document,
    sessionStorage,
    navigator: windowObj.navigator,
    fetch: windowObj.fetch,
    Promise,
    JSON,
    Math,
    Number,
    String,
    Boolean,
    Array,
    Object,
    RegExp,
    console,
  });
  vm.runInContext(src, context, { filename: 'savings-only-banner.js' });

  return {
    window: windowObj,
    document,
    sessionStorage,
    bannerEl,
    runwayEl,
    summaryEl,
    fetchCalls,
    setFetchImpl(fn) {
      activeFetch = fn;
    },
    async flushMicrotasks() {
      for (let i = 0; i < 20; i++) {
        await Promise.resolve();
      }
    },
  };
}

describe('savings-only-banner.js persistent runway banner', () => {
  it('shows banner, formats runway & pot/burn summary, and adds body.living-off-savings-mode when active', async () => {
    const payload = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u1',
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        async json() {
          return payload;
        },
      }),
    });

    await env.flushMicrotasks();

    assert.notEqual(env.bannerEl.style.display, 'none');
    assert.equal(env.runwayEl.textContent, '6 months, 12 days remaining');
    assert.equal(env.summaryEl.textContent, '£12,500.00 pot · £1,950.00/mo');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), true);
    assert.ok(env.sessionStorage.getItem('monmon_los_status_u1'));
  });

  it('hides banner, removes body.living-off-savings-mode, and clears cached entry when deactivated', async () => {
    const cachedActive = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u1',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify(cachedActive),
      },
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        async json() {
          return { enabled: false, userId: 'u1' };
        },
      }),
    });

    await env.flushMicrotasks();

    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);
    assert.equal(env.sessionStorage.getItem('monmon_los_status_u1'), null);
  });

  it('suppresses banner and removes body.living-off-savings-mode when Time Travel cookie is active', async () => {
    const cachedActive = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u1; monmon_time_travel=2026-06-01',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify(cachedActive),
      },
      bodyClasses: ['living-off-savings-mode'],
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        async json() {
          return cachedActive;
        },
      }),
    });

    await env.flushMicrotasks();

    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);

    // Even direct applyBannerState with enabled:true must stay suppressed during Time Travel
    env.window.MonMonLivingOffSavingsBanner.applyBannerState(cachedActive);
    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);
  });

  it('isolates cached entries by user_id cookie so monmon_los_status_u1 is not applied for user_id=u2', async () => {
    const cachedU1 = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u2',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify(cachedU1),
      },
      fetchImpl: async () => {
        throw new Error('Offline');
      },
    });

    await env.flushMicrotasks();

    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);
    assert.equal(env.runwayEl.textContent, '');
  });

  it('keeps valid cached banner visible on offline/failed fetch, while deactivated response clears it', async () => {
    const cachedActive = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u1',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify(cachedActive),
      },
      fetchImpl: async () => {
        throw new Error('Network offline');
      },
    });

    await env.flushMicrotasks();

    assert.notEqual(env.bannerEl.style.display, 'none');
    assert.equal(env.runwayEl.textContent, '6 months, 12 days remaining');
    assert.equal(env.summaryEl.textContent, '£12,500.00 pot · £1,950.00/mo');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), true);
    assert.ok(env.sessionStorage.getItem('monmon_los_status_u1'));

    // Now simulate coming back online with a deactivated response
    env.setFetchImpl(async () => ({
      ok: true,
      status: 200,
      async json() {
        return { enabled: false, userId: 'u1' };
      },
    }));

    await env.window.MonMonLivingOffSavingsBanner.refreshBanner();
    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);
    assert.equal(env.sessionStorage.getItem('monmon_los_status_u1'), null);
  });

  it('clearCache() removes all monmon_los_status_* keys from sessionStorage', async () => {
    const env = createBannerEnv({
      cookie: 'user_id=u1',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify({ enabled: true, userId: 'u1' }),
        monmon_los_status_u2: JSON.stringify({ enabled: true, userId: 'u2' }),
        unrelated_key: 'keep-me',
      },
    });

    await env.flushMicrotasks();

    env.window.MonMonLivingOffSavingsBanner.clearCache();

    assert.equal(env.sessionStorage.getItem('monmon_los_status_u1'), null);
    assert.equal(env.sessionStorage.getItem('monmon_los_status_u2'), null);
    assert.equal(env.sessionStorage.getItem('unrelated_key'), 'keep-me');
  });

  it('formats singular month/day, depleted, and no_burn states cleanly', async () => {
    const env = createBannerEnv({ cookie: 'user_id=u1' });
    await env.flushMicrotasks();

    env.window.MonMonLivingOffSavingsBanner.applyBannerState({
      enabled: true,
      userId: 'u1',
      fullMonths: 1,
      remDays: 1,
      potPence: 50000,
      monthlyBurnPence: 49900,
      status: 'ok',
    });
    assert.equal(env.runwayEl.textContent, '1 month, 1 day remaining');
    assert.equal(env.summaryEl.textContent, '£500.00 pot · £499.00/mo');

    env.window.MonMonLivingOffSavingsBanner.applyBannerState({
      enabled: true,
      userId: 'u1',
      fullMonths: 0,
      remDays: 0,
      potPence: 0,
      monthlyBurnPence: 195000,
      status: 'depleted',
    });
    assert.equal(env.runwayEl.textContent, 'Pot depleted');
    assert.equal(env.summaryEl.textContent, '£0.00 pot · £1,950.00/mo');

    env.window.MonMonLivingOffSavingsBanner.applyBannerState({
      enabled: true,
      userId: 'u1',
      fullMonths: 0,
      remDays: 0,
      potPence: 1250000,
      monthlyBurnPence: 0,
      status: 'no_burn',
    });
    assert.equal(env.runwayEl.textContent, 'No monthly burn configured');
    assert.equal(env.summaryEl.textContent, '£12,500.00 pot · £0.00/mo');
  });

  it('renders and caches banner under monmon_session when HttpOnly user_id cookie is hidden and API returns canonical UUID, while isolating user switches', async () => {
    const alicePayload = {
      enabled: true,
      userId: 'uuid-alice',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const envAlice = createBannerEnv({
      cookie: 'monmon_session=alice; authenticated=true',
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        async json() {
          return alicePayload;
        },
      }),
    });

    await envAlice.flushMicrotasks();

    assert.notEqual(envAlice.bannerEl.style.display, 'none');
    assert.equal(envAlice.runwayEl.textContent, '6 months, 12 days remaining');
    assert.equal(envAlice.summaryEl.textContent, '£12,500.00 pot · £1,950.00/mo');
    assert.equal(envAlice.document.body.classList.contains('living-off-savings-mode'), true);

    const cachedRaw = envAlice.sessionStorage.getItem('monmon_los_status_alice');
    assert.ok(cachedRaw, 'Expected status cached under monmon_los_status_alice');
    const cachedObj = JSON.parse(cachedRaw);
    assert.equal(cachedObj._sessionKey, 'alice');
    assert.equal(cachedObj.userId, 'uuid-alice');

    // Offline reload as alice uses the cached entry even though userId is uuid-alice
    const envAliceOffline = createBannerEnv({
      cookie: 'monmon_session=alice; authenticated=true',
      sessionStorageInitial: { monmon_los_status_alice: cachedRaw },
      fetchImpl: async () => {
        throw new Error('Offline');
      },
    });
    await envAliceOffline.flushMicrotasks();
    assert.notEqual(envAliceOffline.bannerEl.style.display, 'none');
    assert.equal(envAliceOffline.runwayEl.textContent, '6 months, 12 days remaining');
    assert.equal(envAliceOffline.document.body.classList.contains('living-off-savings-mode'), true);

    // Switching to bob (no user_id cookie) must NOT apply alice's cached entry
    const envBob = createBannerEnv({
      cookie: 'monmon_session=bob; authenticated=true',
      sessionStorageInitial: { monmon_los_status_alice: cachedRaw },
      fetchImpl: async () => {
        throw new Error('Offline');
      },
    });
    await envBob.flushMicrotasks();
    assert.equal(envBob.bannerEl.style.display, 'none');
    assert.equal(envBob.document.body.classList.contains('living-off-savings-mode'), false);
  });

  it('clears stale eagerly applied banner when fetch returns mismatched explicit user_id', async () => {
    const cachedU1 = {
      enabled: true,
      userId: 'u1',
      fullMonths: 6,
      remDays: 12,
      potPence: 1250000,
      monthlyBurnPence: 195000,
      status: 'ok',
    };

    const env = createBannerEnv({
      cookie: 'user_id=u1',
      sessionStorageInitial: {
        monmon_los_status_u1: JSON.stringify(cachedU1),
      },
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        async json() {
          return { ...cachedU1, userId: 'u2' };
        },
      }),
    });

    await env.flushMicrotasks();

    assert.equal(env.bannerEl.style.display, 'none');
    assert.equal(env.document.body.classList.contains('living-off-savings-mode'), false);
  });

  it('mirrors savings-only-banner.js identically between public and modules/monmon-rs/public', () => {
    const publicSrc = fs.readFileSync(PUBLIC_BANNER_PATH, 'utf8');
    const monmonSrc = fs.readFileSync(MONMON_BANNER_PATH, 'utf8');
    assert.equal(publicSrc, monmonSrc);
  });

  it('mirrors offline-mode.js identically and includes /savingsOnly in PREWARM_URLS', () => {
    const publicOffline = fs.readFileSync(path.join(ROOT_DIR, 'public/javascripts/offline-mode.js'), 'utf8');
    const monmonOffline = fs.readFileSync(path.join(ROOT_DIR, 'modules/monmon-rs/public/javascripts/offline-mode.js'), 'utf8');
    assert.equal(publicOffline, monmonOffline);
    assert.match(publicOffline, /'\/savingsOnly'/);
    assert.match(publicOffline, /MonMonLivingOffSavingsBanner\.clearCache\(\)/);
  });
});
