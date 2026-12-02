// @ts-check
import { after, before, describe, it } from 'node:test';
import assert from 'node:assert/strict';

const BASE_URL = (process.env.BASE_URL || process.env.MONMON_URL || 'http://127.0.0.1:9000').replace(/\/+$/, '');
const DEMO_USER = process.env.DEMO_USER || 'demo';

/**
 * Extracts `name=value` cookie pairs from `Set-Cookie` headers.
 * @param {Response} res
 * @returns {Record<string, string>}
 */
function parseSetCookies(res) {
  const jar = {};
  const headers = typeof res.headers.getSetCookie === 'function'
    ? res.headers.getSetCookie()
    : (res.headers.get('set-cookie') ? [res.headers.get('set-cookie')] : []);
  for (const raw of headers) {
    if (!raw) continue;
    const firstPart = raw.split(';')[0] || '';
    const eqIdx = firstPart.indexOf('=');
    if (eqIdx > 0) {
      jar[firstPart.slice(0, eqIdx).trim()] = firstPart.slice(eqIdx + 1).trim();
    }
  }
  return jar;
}

/**
 * Drains/cancels a fetch response body so Node HTTP keep-alive sockets close cleanly.
 * @param {Response} res
 */
async function drainBody(res) {
  try {
    await res.body?.cancel();
  } catch (_e) {
    // Ignore already-closed stream
  }
}

/**
 * Fetches JSON from `BASE_URL + path` with optional Cookie header and asserts HTTP 200.
 * @param {string} path
 * @param {string} [cookieHeader]
 */
async function fetchJson(path, cookieHeader) {
  const res = await fetch(`${BASE_URL}${path}`, {
    headers: cookieHeader ? { Cookie: cookieHeader } : undefined,
  });
  assert.equal(res.status, 200, `Expected 200 from GET ${path}, got ${res.status}`);
  return res.json();
}

/**
 * Fetches HTML text from `BASE_URL + path` with optional Cookie header and asserts HTTP 200.
 * @param {string} path
 * @param {string} cookieHeader
 */
async function fetchHtml(path, cookieHeader) {
  const res = await fetch(`${BASE_URL}${path}`, {
    headers: { Cookie: cookieHeader },
  });
  assert.equal(res.status, 200, `Expected 200 from GET ${path}, got ${res.status}`);
  return res.text();
}

/**
 * Submits a URL-encoded form POST without following redirects and drains the response body.
 * @param {string} path
 * @param {string} cookieHeader
 * @param {URLSearchParams} params
 * @returns {Promise<{ status: number, location: string | null }>}
 */
async function postFormManual(path, cookieHeader, params) {
  /** @type {Record<string, string>} */
  const headers = {
    'Content-Type': 'application/x-www-form-urlencoded',
  };
  if (cookieHeader) {
    headers.Cookie = cookieHeader;
  }
  const res = await fetch(`${BASE_URL}${path}`, {
    method: 'POST',
    headers,
    body: params.toString(),
    redirect: 'manual',
  });
  const location = res.headers.get('location');
  await drainBody(res);
  return { status: res.status, location };
}

/**
 * Signs in as the demo user through `/callback` and returns a `Cookie` header string.
 * @returns {Promise<{ cookieHeader: string, cookies: Record<string, string> }>}
 */
async function signInDemo() {
  const res = await fetch(`${BASE_URL}/callback?user_id=${encodeURIComponent(DEMO_USER)}&state=/spog`, {
    redirect: 'manual',
  });
  assert.ok(
    [302, 303, 307].includes(res.status),
    `Expected redirect from /callback, got ${res.status}`
  );
  const cookies = parseSetCookies(res);
  await drainBody(res);

  assert.ok(cookies.user_id, 'Expected user_id cookie from /callback');
  assert.equal(cookies.monmon_session, DEMO_USER, 'Expected monmon_session cookie for demo user');
  assert.equal(cookies.authenticated, 'true', 'Expected authenticated=true cookie');

  const cookieHeader = Object.entries(cookies)
    .map(([k, v]) => `${k}=${v}`)
    .join('; ');
  return { cookieHeader, cookies };
}

/**
 * Posts `/settings/livingOffSavings` for the authenticated cookie jar.
 * @param {string} cookieHeader
 * @param {{ enabled: boolean, payday?: number, planKey?: string }} opts
 */
async function postLivingOffSavings(cookieHeader, { enabled, payday = 1, planKey = 'active_pot' }) {
  const params = new URLSearchParams();
  if (enabled) {
    params.set('living_off_savings', 'on');
  }
  params.set('living_off_savings_payday', String(payday));
  params.set('living_off_savings_plan_key', planKey);
  return postFormManual('/settings/livingOffSavings', cookieHeader, params);
}

describe('Savings Only & Living Off Savings Contract Tests (Real PostgreSQL + monmon-rs)', () => {
  /** @type {string} */
  let cookieHeader = '';
  /** @type {number | null} */
  let initialSavingsPlanId = null;
  /** @type {number | null} */
  let initialSavingsPercentage = null;

  before(async () => {
    const session = await signInDemo();
    cookieHeader = session.cookieHeader;

    const reset = await postLivingOffSavings(cookieHeader, {
      enabled: false,
      payday: 1,
      planKey: 'active_pot',
    });
    assert.ok([302, 303, 307].includes(reset.status), `Reset failed with status ${reset.status}`);

    const plan = await fetchJson(`/api/savings-plan?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    initialSavingsPlanId = plan.id;
    initialSavingsPercentage = plan.savingsPercentage;
    assert.ok(
      initialSavingsPlanId !== null && initialSavingsPlanId !== undefined,
      'Expected initialSavingsPlanId to be non-null so the 15% Savings Plan check cannot silently skip'
    );
    assert.equal(typeof initialSavingsPercentage, 'number', 'Expected numeric initialSavingsPercentage');
  });

  after(async () => {
    if (!cookieHeader) return;
    await postLivingOffSavings(cookieHeader, {
      enabled: false,
      payday: 1,
      planKey: 'active_pot',
    });
    if (initialSavingsPlanId !== null && initialSavingsPercentage !== null) {
      await postFormManual(
        '/savingsPlan/updatePercentage',
        cookieHeader,
        new URLSearchParams({
          planId: String(initialSavingsPlanId),
          savingsPercentage: String(initialSavingsPercentage),
        })
      );
    }
  });

  it('enforces auth guards and returns clean unauthenticated status defaults (even with ?userId=demo)', async () => {
    for (const path of ['/savingsOnly', `/savingsOnly?userId=${encodeURIComponent(DEMO_USER)}`]) {
      const pageRes = await fetch(`${BASE_URL}${path}`, { redirect: 'manual' });
      const pageLocation = pageRes.headers.get('location') || '';
      await drainBody(pageRes);
      assert.ok([302, 303, 307].includes(pageRes.status), `Expected auth redirect for ${path}, got ${pageRes.status}`);
      assert.match(pageLocation, /\/login/);
    }

    for (const path of ['/api/savingsOnly', `/api/savingsOnly?userId=${encodeURIComponent(DEMO_USER)}`]) {
      const apiRes = await fetch(`${BASE_URL}${path}`);
      await drainBody(apiRes);
      assert.equal(apiRes.status, 401, `Expected 401 for unauthenticated ${path}`);
    }

    for (const path of ['/api/savingsOnly/status', `/api/savingsOnly/status?userId=${encodeURIComponent(DEMO_USER)}`]) {
      const statusJson = await fetchJson(path);
      assert.equal(statusJson.authenticated, false);
      assert.equal(statusJson.enabled, false);
      assert.equal(statusJson.potPence, 0);
      assert.equal(statusJson.monthlyBurnPence, 0);
    }

    // Unauthenticated POST /settings/livingOffSavings must redirect to login and never mutate demo
    const unauthPost = await postLivingOffSavings('', {
      enabled: true,
      payday: 15,
      planKey: 'gruelling',
    });
    assert.ok(
      [302, 303, 307].includes(unauthPost.status),
      `Expected auth redirect for unauthenticated POST /settings/livingOffSavings, got ${unauthPost.status}`
    );
    assert.match(unauthPost.location || '', /\/login/);

    const statusAfterUnauthPost = await fetchJson('/api/savingsOnly/status', cookieHeader);
    assert.equal(statusAfterUnauthPost.enabled, false, 'Unauthenticated POST must not mutate demo');
    assert.equal(statusAfterUnauthPost.potPence, 0);
    assert.equal(statusAfterUnauthPost.monthlyBurnPence, 0);
  });

  it('GET /savingsOnly renders Savings Only with SHORT_TERM_SAVINGS pot and excludes LONG_TERM_SAVINGS', async () => {
    const res = await fetch(`${BASE_URL}/savingsOnly`, {
      headers: { Cookie: cookieHeader },
    });
    assert.equal(res.status, 200);
    assert.match(res.headers.get('content-type') || '', /text\/html/);

    const html = await res.text();
    assert.ok(html.includes('Savings Only'), 'Expected /savingsOnly HTML to contain "Savings Only"');
    assert.ok(html.includes('Emergency Savings Pot'), 'Expected SHORT_TERM_SAVINGS account "Emergency Savings Pot"');
    assert.ok(!html.includes('Vanguard S&S ISA'), 'LONG_TERM_SAVINGS account "Vanguard S&S ISA" must be excluded');
    assert.ok(!html.includes('Vanguard S&amp;S ISA'), 'HTML-escaped LONG_TERM_SAVINGS account must also be excluded');
    assert.ok(html.includes('id="savings-only-plan-select"'), 'Expected spending plan selector');
    assert.ok(html.includes('id="runway-months-days"'), 'Expected runway months/days element');
    assert.ok(html.includes('id="burn-monthly-total"'), 'Expected burn monthly total element');
  });

  it('GET /api/savingsOnly returns exact non-earmarked SHORT_TERM_SAVINGS potPence and includes gruelling option', async () => {
    const data = await fetchJson('/api/savingsOnly', cookieHeader);

    assert.ok(Array.isArray(data.accounts), 'accounts must be an array');
    assert.ok(Array.isArray(data.excludedAccounts), 'excludedAccounts must be an array');
    assert.ok(Array.isArray(data.spendingPlans), 'spendingPlans must be an array');

    const includedNames = data.accounts.map((a) => a.name);
    const excludedNames = data.excludedAccounts.map((a) => a.name);
    assert.ok(includedNames.includes('Emergency Savings Pot'), 'Expected Emergency Savings Pot in included accounts');
    assert.ok(!includedNames.includes('Vanguard S&S ISA'), 'Vanguard S&S ISA must not be in accounts');
    assert.ok(!excludedNames.includes('Vanguard S&S ISA'), 'Vanguard S&S ISA must not be in excludedAccounts');

    const summedPence = data.accounts.reduce(
      (sum, acc) => sum + Math.round(Number(acc.latestBalance) * 100),
      0
    );
    assert.equal(data.potPence, Math.max(0, summedPence), 'potPence must strictly equal sum of non-earmarked SHORT_TERM_SAVINGS balances');
    assert.equal(data.potPence, 350000, 'Seeded demo Emergency Savings Pot balance is £3,500.00 (350000p)');

    const gruelling = data.spendingPlans.find((p) => p.key === 'gruelling');
    assert.ok(gruelling, 'spendingPlans must include gruelling');
    assert.equal(gruelling.name, 'Gruelling');
    assert.equal(gruelling.total, 216.67);
  });

  it('GET /api/savingsOnly/status initially returns enabled: false with zero burn/pot', async () => {
    const status = await fetchJson('/api/savingsOnly/status', cookieHeader);
    assert.equal(status.authenticated, true);
    assert.equal(status.enabled, false);
    assert.equal(status.potPence, 0);
    assert.equal(status.monthlyBurnPence, 0);
  });

  it('activates Living off Savings via POST /settings/livingOffSavings, updates all domain endpoints non-destructively, and restores cleanly on deactivation', async () => {
    const baselineSpog = await fetchJson(`/api/spog/metrics?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(baselineSpog.livingOffSavingsActive, false);

    // Temporarily set a non-zero savings percentage (15%) so we verify Savings Plan pauses at 0% and restores cleanly
    assert.ok(initialSavingsPlanId !== null, 'initialSavingsPlanId must be populated');
    const pctRes = await postFormManual(
      '/savingsPlan/updatePercentage',
      cookieHeader,
      new URLSearchParams({
        planId: String(initialSavingsPlanId),
        savingsPercentage: '15',
      })
    );
    assert.ok([302, 303, 307].includes(pctRes.status), `Expected redirect updating savings percentage, got ${pctRes.status}`);

    const preActivePlan = await fetchJson(`/api/savings-plan?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(preActivePlan.savingsPercentage, 15);
    assert.ok(preActivePlan.targetAmount > 0, 'Pre-activation targetAmount should be > 0 at 15%');

    // 1. Activate Living off Savings mode: payday=10, plan=gruelling
    const activateRes = await postLivingOffSavings(cookieHeader, {
      enabled: true,
      payday: 10,
      planKey: 'gruelling',
    });
    assert.ok(
      [302, 303, 307].includes(activateRes.status),
      `Expected redirect from POST /settings/livingOffSavings, got ${activateRes.status}`
    );
    assert.equal(
      activateRes.location,
      '/settings#living-off-savings-card',
      'POST /settings/livingOffSavings must redirect to /settings#living-off-savings-card'
    );

    // 2. Verify /api/savingsOnly/status after activation
    const statusAfter = await fetchJson('/api/savingsOnly/status', cookieHeader);
    assert.equal(statusAfter.authenticated, true);
    assert.equal(statusAfter.enabled, true);
    assert.equal(statusAfter.payday, 10);
    assert.equal(statusAfter.spendingPlanName, 'Gruelling');
    assert.equal(statusAfter.potPence, 350000);
    assert.ok(statusAfter.monthlyBurnPence > 21667, 'monthlyBurnPence must include Gruelling + outgoings');
    assert.equal(statusAfter.status, 'ok');

    // 2b. Verify unauthenticated ?userId=demo & authenticated cross-user ?userId=other cannot bypass auth or leak/mutate demo while active
    const unauthActivePage = await fetch(`${BASE_URL}/savingsOnly?userId=${encodeURIComponent(DEMO_USER)}`, { redirect: 'manual' });
    await drainBody(unauthActivePage);
    assert.ok([302, 303, 307].includes(unauthActivePage.status));
    assert.match(unauthActivePage.headers.get('location') || '', /\/login/);

    const unauthActiveApi = await fetch(`${BASE_URL}/api/savingsOnly?userId=${encodeURIComponent(DEMO_USER)}`);
    await drainBody(unauthActiveApi);
    assert.equal(unauthActiveApi.status, 401);

    const unauthActiveStatus = await fetchJson(`/api/savingsOnly/status?userId=${encodeURIComponent(DEMO_USER)}`);
    assert.equal(unauthActiveStatus.authenticated, false);
    assert.equal(unauthActiveStatus.enabled, false);
    assert.equal(unauthActiveStatus.potPence, 0);
    assert.equal(unauthActiveStatus.monthlyBurnPence, 0);

    const unauthDisablePost = await postLivingOffSavings('', {
      enabled: false,
      payday: 1,
      planKey: 'active_pot',
    });
    assert.ok([302, 303, 307].includes(unauthDisablePost.status));
    assert.match(unauthDisablePost.location || '', /\/login/);

    const statusStillActive = await fetchJson('/api/savingsOnly/status', cookieHeader);
    assert.equal(statusStillActive.enabled, true, 'Unauthenticated POST must not disable active demo state');
    assert.equal(statusStillActive.payday, 10);

    const crossUserStatus = await fetchJson('/api/savingsOnly/status?userId=attacker_other_user', cookieHeader);
    assert.equal(crossUserStatus.userId, statusAfter.userId, 'Authenticated session must ignore ?userId= query override');
    assert.equal(crossUserStatus.enabled, true);
    assert.equal(crossUserStatus.payday, 10);

    const crossUserApi = await fetchJson('/api/savingsOnly?userId=attacker_other_user', cookieHeader);
    assert.equal(crossUserApi.userId, statusAfter.userId, 'Authenticated /api/savingsOnly must ignore ?userId= query override');

    // 3. Verify /api/spog/metrics after activation
    const spogAfter = await fetchJson(`/api/spog/metrics?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(spogAfter.livingOffSavingsActive, true);
    assert.equal(spogAfter.savingsPlanTotal, 0);
    assert.equal(
      Math.round(spogAfter.surplus * 100),
      21667,
      `Expected SPOG surplus 216.67, got ${spogAfter.surplus}`
    );
    assert.equal(
      Math.round(spogAfter.incomingTotal * 100),
      Math.round((spogAfter.surplus + spogAfter.outgoingTotal + spogAfter.yearlyBillsReserve) * 100),
      'SPOG incomingTotal must equal surplus + outgoingTotal + yearlyBillsReserve'
    );
    assert.equal(spogAfter.nextPayDay, 10);

    // 4. Verify /myIncomings still lists existing incoming with a Paused badge (non-destructive)
    const incomingsHtml = await fetchHtml('/myIncomings', cookieHeader);
    assert.ok(incomingsHtml.includes('Senior Software Engineer Salary'), 'Existing salary incoming must remain listed');
    assert.ok(incomingsHtml.includes('incoming-paused-badge'), 'Paused badge class must be rendered on /myIncomings');
    assert.ok(incomingsHtml.includes('Paused'), 'Paused badge text must be rendered on /myIncomings');
    assert.ok(incomingsHtml.includes('Savings Drawdown'), 'Savings Drawdown card must be rendered on /myIncomings');

    // 5. Verify /api/savings-plan pauses savings at 0% / £0.00
    const planAfter = await fetchJson(`/api/savings-plan?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(planAfter.livingOffSavingsActive, true);
    assert.equal(planAfter.savingsPercentage, 0);
    assert.equal(planAfter.targetAmount, 0);

    // 6. Verify /transfers marks Living off Savings Drawdown as active source
    const transfersHtml = await fetchHtml('/transfers', cookieHeader);
    assert.ok(transfersHtml.includes('Living off Savings Drawdown'), 'Expected Living off Savings Drawdown badge on /transfers');

    // 7. Verify Time Travel ignores Living off Savings mode and evaluates historical salary
    const ttCookies = `${cookieHeader}; monmon_time_travel=2026-11-01`;
    const ttStatus = await fetchJson('/api/savingsOnly/status', ttCookies);
    assert.equal(ttStatus.enabled, false, 'Time Travel must suppress Living off Savings status');
    assert.equal(ttStatus.potPence, 0);
    assert.equal(ttStatus.monthlyBurnPence, 0);

    const ttSpog = await fetchJson(`/api/spog/metrics?userId=${encodeURIComponent(DEMO_USER)}`, ttCookies);
    assert.equal(ttSpog.livingOffSavingsActive, false, 'Time Travel SPOG must never enter Living off Savings mode');

    // 8. Deactivate Living off Savings (unchecked) and verify complete restoration
    const deactivateRes = await postLivingOffSavings(cookieHeader, {
      enabled: false,
      payday: 10,
      planKey: 'gruelling',
    });
    assert.ok([302, 303, 307].includes(deactivateRes.status));
    assert.equal(deactivateRes.location, '/settings#living-off-savings-card');

    const statusRestored = await fetchJson('/api/savingsOnly/status', cookieHeader);
    assert.equal(statusRestored.enabled, false);
    assert.equal(statusRestored.potPence, 0);
    assert.equal(statusRestored.monthlyBurnPence, 0);

    const spogRestored = await fetchJson(`/api/spog/metrics?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(spogRestored.livingOffSavingsActive, false);
    assert.equal(
      Math.round(spogRestored.incomingTotal * 100),
      Math.round(baselineSpog.incomingTotal * 100),
      'Deactivation must restore original SPOG incomingTotal'
    );
    assert.equal(
      spogRestored.nextPayDay,
      baselineSpog.nextPayDay,
      'Deactivation must restore original SPOG nextPayDay (25)'
    );
    assert.equal(spogRestored.nextPayDay, 25);

    const incomingsRestoredHtml = await fetchHtml('/myIncomings', cookieHeader);
    assert.ok(incomingsRestoredHtml.includes('Senior Software Engineer Salary'));
    assert.ok(
      !incomingsRestoredHtml.includes('incoming-paused-badge'),
      'Paused badge must be removed from /myIncomings after deactivation'
    );
    assert.ok(
      !incomingsRestoredHtml.includes('incomings-savings-drawdown-card'),
      'Savings Drawdown card must be removed from /myIncomings after deactivation'
    );

    const planRestored = await fetchJson(`/api/savings-plan?userId=${encodeURIComponent(DEMO_USER)}`, cookieHeader);
    assert.equal(planRestored.livingOffSavingsActive, false);
    assert.equal(planRestored.savingsPercentage, 15, 'Original 15% savings plan percentage must be intact after deactivation');
  });
});
