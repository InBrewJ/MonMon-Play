// @ts-check
const { test, expect } = require('@playwright/test');

const DEMO_USER = process.env.DEMO_USER || 'demo';

/**
 * Signs in via `/callback` so `monmon-rs` sets the exact HttpOnly `user_id` UUID
 * cookie and non-HttpOnly `monmon_session` cookie used in real browser sessions.
 * @param {import('@playwright/test').Page} page
 */
async function signInAsDemo(page) {
  await page.goto(`/callback?user_id=${encodeURIComponent(DEMO_USER)}&state=/spog`, {
    waitUntil: 'load',
  });
  await expect(page).toHaveURL(/\/spog/);
  await expect(page).toHaveTitle(/MonMon SPOG/);
}

/**
 * Resets Living off Savings mode to disabled via authenticated browser fetch.
 * Keeps demo user DB state clean before and after tests even on early failures.
 * @param {import('@playwright/test').Page} page
 */
async function resetLivingOffSavingsMode(page) {
  await page.evaluate(async () => {
    try {
      const body = new URLSearchParams({
        living_off_savings_payday: '1',
        living_off_savings_plan_key: 'active_pot',
      });
      await fetch('/settings/livingOffSavings', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
        body: body.toString(),
      });
      if (window.MonMonLivingOffSavingsBanner && typeof window.MonMonLivingOffSavingsBanner.clearCache === 'function') {
        window.MonMonLivingOffSavingsBanner.clearCache();
      }
    } catch (_e) {
      // Best-effort cleanup
    }
  });
}

/**
 * Asserts the persistent Living off Savings banner and body class are visible on the current page.
 * @param {import('@playwright/test').Page} page
 */
async function expectLivingOffSavingsBannerActive(page) {
  const banner = page.locator('#monmon-living-off-savings-banner');
  await expect(banner).toBeVisible({ timeout: 10000 });
  await expect(banner).toContainText('LIVING OFF SAVINGS');
  await expect(page.locator('#los-banner-runway')).toHaveText(/\d+ months?, \d+ days? remaining/);
  await expect(page.locator('#los-banner-summary')).toContainText('pot');
  await expect(page.locator('body')).toHaveClass(/living-off-savings-mode/);
}

/**
 * Asserts the persistent Living off Savings banner and body class are hidden on the current page.
 * @param {import('@playwright/test').Page} page
 */
async function expectLivingOffSavingsBannerHidden(page) {
  const banner = page.locator('#monmon-living-off-savings-banner');
  await expect(banner).toBeHidden({ timeout: 10000 });
  await expect(page.locator('body')).not.toHaveClass(/living-off-savings-mode/);
}

test.describe('Savings Only & Living Off Savings Mode E2E (Desktop + Mobile)', () => {
  test.afterEach(async ({ page }) => {
    if (!page.isClosed()) {
      await resetLivingOffSavingsMode(page);
    }
  });

  test('navigates via drawer, recalculates runway live, activates Living off Savings globally, and restores cleanly on deactivation', async ({ page, isMobile }) => {
    test.setTimeout(60000);

    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', (err) => {
      pageErrors.push(err.message);
    });

    // 1. Sign in as demo and guarantee clean initial disabled state
    await signInAsDemo(page);
    await resetLivingOffSavingsMode(page);
    await page.reload({ waitUntil: 'load' });
    await expectLivingOffSavingsBannerHidden(page);

    // Navigate to /savingsOnly via nav drawer (Plans -> Savings Only)
    const navToggle = page.locator('#nav-toggle');
    await expect(navToggle).toBeVisible();
    await navToggle.click();

    const navDrawer = page.locator('#nav-drawer');
    await expect(navDrawer).toHaveClass(/open/);

    const plansGroup = page.locator('#nav-group-plans');
    const isPlansOpen = await plansGroup.evaluate((el) => el.classList.contains('open'));
    if (!isPlansOpen) {
      await plansGroup.locator('.drawer-group-toggle').click();
    }
    await expect(plansGroup).toHaveClass(/open/);

    const savingsOnlyNavLink = page.locator('#sub-group-plans a[href="/savingsOnly"]');
    await expect(savingsOnlyNavLink).toBeVisible();
    await Promise.all([
      page.waitForURL('**/savingsOnly'),
      savingsOnlyNavLink.click(),
    ]);
    await page.waitForLoadState('load');

    await expect(page).toHaveTitle(/Savings Only/);
    await expect(page.locator('main h2')).toContainText('Savings Only');

    // 2. Verify headline runway card, pot total, and contributing SHORT_TERM_SAVINGS account
    const runwayCard = page.locator('#savings-only-card-runway');
    const runwayMonthsDays = page.locator('#runway-months-days');
    await expect(runwayCard).toBeVisible();
    await expect(runwayMonthsDays).toHaveText(/\d+ months?, \d+ days?/);
    await expect(page.locator('#runway-decimal-months')).toHaveText(/\d+\.\d+ months/);
    await expect(page.locator('#runway-end-date')).toContainText('Est. until');

    const initialRunwayText = (await runwayMonthsDays.innerText()).trim();

    if (isMobile) {
      await page.locator('#savings-only-deck-nav .deck-nav-pill[data-target="savings-only-card-pot"]').click();
    }
    const potTotal = page.locator('#savings-only-pot-total');
    await expect(potTotal).toBeVisible();
    await expect(potTotal).toHaveText('£3500.00');

    // Contributing SHORT_TERM_SAVINGS account (desktop table vs mobile Stacked Action Card)
    if (isMobile) {
      const mobileCard = page.locator('.mobile-cards-view .item-card', { hasText: 'Emergency Savings Pot' });
      await expect(mobileCard).toBeVisible();
      await expect(mobileCard).toContainText('£3500.00');
    } else {
      const desktopRow = page.locator('.desktop-view tr', { hasText: 'Emergency Savings Pot' });
      await expect(desktopRow).toBeVisible();
      await expect(desktopRow).toContainText('£3500.00');
    }
    await expect(page.locator('body')).not.toContainText('Vanguard S&S ISA');

    // Switch #savings-only-plan-select to Gruelling and assert live recalculation WITHOUT page reload
    if (isMobile) {
      await page.locator('#savings-only-deck-nav .deck-nav-pill[data-target="savings-only-card-burn"]').click();
    }

    const planSelect = page.locator('#savings-only-plan-select');
    const burnSpendingPlan = page.locator('#burn-spending-plan');
    const burnMonthlyTotal = page.locator('#burn-monthly-total');
    await expect(planSelect).toBeVisible();
    const initialBurnText = (await burnMonthlyTotal.innerText()).trim();

    await page.evaluate(() => {
      window.__savingsOnlyNoReloadMarker = 'intact';
    });

    await planSelect.selectOption('gruelling');

    const markerAfter = await page.evaluate(() => window.__savingsOnlyNoReloadMarker);
    expect(markerAfter).toBe('intact');
    await expect(burnSpendingPlan).toHaveText('£216.67');

    const updatedBurnText = (await burnMonthlyTotal.innerText()).trim();
    expect(updatedBurnText).not.toBe(initialBurnText);
    expect(updatedBurnText).toMatch(/^£\d+\.\d{2}$/);

    // Verify exact expected runway and +1/+2 month milestones match DOM
    const expectedRunway = await page.evaluate(() => {
      const sel = document.getElementById('savings-only-plan-select');
      const pot = parseInt(sel.getAttribute('data-pot-pence'), 10);
      const out = parseInt(sel.getAttribute('data-outgoings-pence'), 10);
      const res = parseInt(sel.getAttribute('data-reserve-pence'), 10);
      const today = sel.getAttribute('data-today');
      const opt = sel.options[sel.selectedIndex];
      const planPence = parseInt(opt.getAttribute('data-plan-pence'), 10);
      const burn = planPence + out + res;
      const proj = window.MonMonSavingsOnly.computeRunway(pot, burn, today);
      const fullMonths = Math.floor(pot / burn);
      const m1 = fullMonths + 1;
      const m2 = fullMonths + 2;
      const fmt = (p) => '£' + (p / 100).toFixed(2);
      return {
        label:
          proj.fullMonths + ' ' + (proj.fullMonths === 1 ? 'month' : 'months') + ', ' +
          proj.remDays + ' ' + (proj.remDays === 1 ? 'day' : 'days'),
        milestone1: fmt(m1 * burn - pot) + ' more for ' + m1 + (m1 === 1 ? ' month' : ' months'),
        milestone2: fmt(m2 * burn - pot) + ' more for ' + m2 + (m2 === 1 ? ' month' : ' months'),
      };
    });

    if (isMobile) {
      await page.locator('#savings-only-deck-nav .deck-nav-pill[data-target="savings-only-card-runway"]').click();
    }
    await expect(runwayMonthsDays).toHaveText(expectedRunway.label);
    expect((await runwayMonthsDays.innerText()).trim()).not.toBe(initialRunwayText);
    await expect(page.locator('#runway-milestones')).toBeVisible();
    await expect(page.locator('#runway-milestone-1-text')).toHaveText(expectedRunway.milestone1);
    await expect(page.locator('#runway-milestone-2-text')).toHaveText(expectedRunway.milestone2);

    // Clicking the individual account Balances button selects that exact account on /myBalances
    const balanceBtn = isMobile
      ? page.locator('.mobile-cards-view .item-card', { hasText: 'Emergency Savings Pot' }).locator('a[href^="/myBalances?accountId="]')
      : page.locator('.desktop-view tr', { hasText: 'Emergency Savings Pot' }).locator('a[href^="/myBalances?accountId="]');
    await expect(balanceBtn).toBeVisible();
    const balanceHref = await balanceBtn.getAttribute('href');
    const expectedAccountId = new URL(balanceHref, 'http://localhost').searchParams.get('accountId');
    expect(expectedAccountId).toMatch(/^\d+$/);

    await Promise.all([
      page.waitForURL(`**/myBalances?accountId=${expectedAccountId}`),
      balanceBtn.click(),
    ]);
    await page.waitForLoadState('load');
    await expect(page.locator('#account')).toHaveValue(expectedAccountId);

    // 3. Navigate to /settings, enable Living off savings mode (payday 10, plan Gruelling)
    await page.goto('/settings', { waitUntil: 'load' });
    await expect(page).toHaveTitle(/Settings/);

    const losCard = page.locator('#living-off-savings-card');
    await expect(losCard).toBeVisible();
    await expect(page.locator('#living-off-savings-status-badge')).toHaveText('OFF');

    await page.locator('#living-off-savings-toggle').check();
    await page.locator('#living-off-savings-payday').fill('10');
    await page.locator('#living-off-savings-plan-key').selectOption('gruelling');

    await Promise.all([
      page.waitForURL('**/settings#living-off-savings-card'),
      page.locator('#living-off-savings-submit').click(),
    ]);
    await page.waitForLoadState('load');

    await expect(page.locator('#living-off-savings-status-badge')).toHaveText('ACTIVE');
    await expectLivingOffSavingsBannerActive(page);

    // 4. Navigate to /spog, /myIncomings, and /transfers; verify banner persists & domain updates render
    await page.goto('/spog', { waitUntil: 'load' });
    await expectLivingOffSavingsBannerActive(page);
    const drawdownCell = page.locator('#spog-savings-drawdown-cell');
    await expect(drawdownCell).toBeVisible();
    await expect(drawdownCell).toContainText('Savings Drawdown');

    if (isMobile) {
      await page.locator('.spog-nav-pill[data-target="spog-card-savings"]').click();
    }
    await expect(page.locator('#spog-savings-plan-paused-note')).toBeVisible();

    await page.goto('/myIncomings', { waitUntil: 'load' });
    await expectLivingOffSavingsBannerActive(page);
    await expect(page.locator('#incomings-savings-drawdown-card')).toBeVisible();
    await expect(page.locator('#incomings-savings-drawdown-card')).toContainText('Savings Drawdown');

    if (isMobile) {
      const mobileSalary = page.locator('.mobile-cards-view .item-card', { hasText: 'Senior Software Engineer Salary' });
      await expect(mobileSalary).toBeVisible();
      await expect(mobileSalary.locator('.incoming-paused-badge')).toHaveText('Paused');
    } else {
      const desktopSalary = page.locator('.desktop-view tr', { hasText: 'Senior Software Engineer Salary' });
      await expect(desktopSalary).toBeVisible();
      await expect(desktopSalary.locator('.incoming-paused-badge')).toHaveText('Paused');
    }

    await page.goto('/transfers', { waitUntil: 'load' });
    await expectLivingOffSavingsBannerActive(page);
    const losSourceBadge = page.locator('#transfers-next-los-source-badge');
    await expect(losSourceBadge).toBeVisible();
    await expect(losSourceBadge).toContainText('Living off Savings Drawdown');

    // 5. Return to /settings, disable Living off savings mode, and verify clean restoration
    await page.goto('/settings', { waitUntil: 'load' });
    await expect(page.locator('#living-off-savings-toggle')).toBeChecked();
    await page.locator('#living-off-savings-toggle').uncheck();

    await Promise.all([
      page.waitForURL('**/settings#living-off-savings-card'),
      page.locator('#living-off-savings-submit').click(),
    ]);
    await page.waitForLoadState('load');

    await expect(page.locator('#living-off-savings-status-badge')).toHaveText('OFF');
    await expectLivingOffSavingsBannerHidden(page);

    await page.goto('/spog', { waitUntil: 'load' });
    await expectLivingOffSavingsBannerHidden(page);
    await expect(page.locator('#spog-savings-drawdown-cell')).toHaveCount(0);
    await expect(page.locator('#allowances-box')).toHaveAttribute('data-incoming', '4000.00');
    await expect(page.locator('#spog-card-pot')).toContainText(/Income\s*\(£4,?000\.00\)/);

    const restoredMetrics = await page.evaluate(async () => {
      const r = await fetch('/api/spog/metrics?userId=demo', { cache: 'no-store' });
      return r.json();
    });
    expect(restoredMetrics.livingOffSavingsActive).toBe(false);
    expect(restoredMetrics.incomingTotal).toBe(4000);
    expect(restoredMetrics.nextPayDay).toBe(25);

    if (isMobile) {
      await page.locator('.spog-nav-pill[data-target="spog-card-savings"]').click();
    }
    await expect(page.locator('#next-payday-ddmmyyyy')).toHaveText(restoredMetrics.nextPayDate);

    // Filter out benign missing favicon/offline/font noise just like existing specs
    const relevantConsoleErrors = consoleErrors.filter(
      (e) => !e.includes('favicon') && !e.includes('fontawesome-free')
    );
    expect(relevantConsoleErrors).toEqual([]);
    expect(pageErrors).toEqual([]);
  });
});
