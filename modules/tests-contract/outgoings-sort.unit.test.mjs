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
const TEMPLATE_PATH = path.join(ROOT_DIR, 'modules/monmon-rs/templates/outgoings.html');

function extractInlineScript() {
  const html = fs.readFileSync(TEMPLATE_PATH, 'utf8');
  const startMarker = '<script>';
  const startIdx = html.lastIndexOf(startMarker);
  assert.ok(startIdx !== -1, 'outgoings.html must contain an inline <script> block');
  const endIdx = html.indexOf('</script>', startIdx);
  assert.ok(endIdx !== -1, 'outgoings.html inline <script> block must be closed');
  let script = html.slice(startIdx + startMarker.length, endIdx);
  // Replace the single Askama conditional in closeOutgoingModal so the script runs cleanly in Node vm
  script = script.replace(
    /\{%\s*if editing\s*%\}[\s\S]*?\{%\s*else\s*%\}([\s\S]*?)\{%\s*endif\s*%\}/g,
    '$1'
  );
  return script;
}

class FakeElement {
  constructor(tag, id, classes, attrs) {
    this.tag = tag;
    this.id = id || '';
    this.classes = new Set(classes || []);
    this.attrs = Object.assign({}, attrs || {});
    this.style = { display: '' };
    this.children = [];
    this.parentNode = null;
    this.value = '';
    this.classList = {
      add: (c) => this.classes.add(c),
      remove: (c) => this.classes.delete(c),
      contains: (c) => this.classes.has(c),
    };
  }

  getAttribute(name) {
    return Object.prototype.hasOwnProperty.call(this.attrs, name) ? String(this.attrs[name]) : null;
  }

  setAttribute(name, val) {
    this.attrs[name] = String(val);
  }

  appendChild(child) {
    if (child.parentNode) {
      const idx = child.parentNode.children.indexOf(child);
      if (idx !== -1) child.parentNode.children.splice(idx, 1);
    }
    child.parentNode = this;
    this.children.push(child);
    return child;
  }

  insertBefore(child, refNode) {
    if (!refNode) return this.appendChild(child);
    if (child.parentNode) {
      const oldIdx = child.parentNode.children.indexOf(child);
      if (oldIdx !== -1) child.parentNode.children.splice(oldIdx, 1);
    }
    const idx = this.children.indexOf(refNode);
    if (idx === -1) {
      return this.appendChild(child);
    }
    child.parentNode = this;
    this.children.splice(idx, 0, child);
    return child;
  }

  matches(selector) {
    if (selector === 'tr.outgoing-row') return this.tag === 'tr' && this.classes.has('outgoing-row');
    if (selector === '.outgoing-card') return this.classes.has('outgoing-card');
    if (selector === 'tr[data-is-yearly], .item-card[data-is-yearly]') {
      return (this.tag === 'tr' || this.classes.has('item-card')) && this.getAttribute('data-is-yearly') !== null;
    }
    if (selector === '.outgoings-tab-btn') return this.classes.has('outgoings-tab-btn');
    if (selector === 'a.btn-edit[data-base-href]') return false;
    return false;
  }

  querySelectorAll(selector) {
    return this.children.filter((c) => c.matches(selector));
  }
}

function createHarness({ todayDay, todayMonth, items }) {
  const tbody = new FakeElement('tbody', 'tbody');
  const mobileView = new FakeElement('div', 'mobile-view', ['mobile-cards-view']);

  const dividerRow = new FakeElement('tr', 'today-divider-row', ['today-divider-row'], {
    'data-today-day': todayDay,
    'data-today-month': todayMonth,
  });
  const dividerCard = new FakeElement('div', 'today-divider-card', ['today-divider-mobile'], {
    'data-today-day': todayDay,
    'data-today-month': todayMonth,
  });
  tbody.appendChild(dividerRow);
  mobileView.appendChild(dividerCard);

  for (const item of items) {
    const attrs = {
      'data-is-yearly': item.isYearly ? 'true' : 'false',
      'data-is-paused': item.isPaused ? 'true' : 'false',
      'data-is-due-now': item.isDueNow ? 'true' : 'false',
      'data-is-calculated': item.isCalculated ? 'true' : 'false',
      'data-outgoing-month': item.month || 0,
      'data-outgoing-day': item.day,
      'data-effective-day': item.effectiveDay ?? item.day,
      'data-outgoing-id': item.id,
      'data-test-name': item.name,
    };
    const row = new FakeElement('tr', `outgoing-${item.id}`, ['outgoing-row'], attrs);
    const card = new FakeElement('div', `card-outgoing-${item.id}`, ['item-card', 'outgoing-card'], attrs);
    tbody.appendChild(row);
    mobileView.appendChild(card);
  }

  const tabs = ['active', 'yearly', 'paused', 'all'].map(
    (tab) => new FakeElement('button', `tab-${tab}`, ['outgoings-tab-btn'], { 'data-tab': tab })
  );
  const configPanel = new FakeElement('div', 'yearly-bills-config-panel');
  const outgoingReturnTab = new FakeElement('input', 'outgoing-return-tab');
  const pauseReturnTab = new FakeElement('input', 'pause-return-tab');

  const byId = {
    'today-divider-row': dividerRow,
    'today-divider-card': dividerCard,
    'yearly-bills-config-panel': configPanel,
    'outgoing-return-tab': outgoingReturnTab,
    'pause-return-tab': pauseReturnTab,
  };

  const doc = {
    getElementById: (id) => byId[id] || null,
    querySelector: (sel) => {
      if (sel === '#outgoings-table tbody') return tbody;
      if (sel === '.mobile-cards-view') return mobileView;
      return null;
    },
    querySelectorAll: (sel) => {
      if (sel === '.outgoings-tab-btn') return tabs;
      if (sel === 'tr[data-is-yearly], .item-card[data-is-yearly]') {
        return [...tbody.querySelectorAll(sel), ...mobileView.querySelectorAll(sel)];
      }
      if (sel === 'a.btn-edit[data-base-href]') return [];
      return [];
    },
    addEventListener: () => {},
  };

  const win = {
    location: { pathname: '/myOutgoings', search: '', hash: '' },
    addEventListener: () => {},
  };

  const context = vm.createContext({
    document: doc,
    window: win,
    history: { replaceState: () => {} },
    URLSearchParams,
    console,
  });

  vm.runInContext(extractInlineScript(), context, { filename: 'outgoings.html:script' });

  const visibleOrder = (container) =>
    container.children
      .filter((el) => el.style.display !== 'none')
      .map((el) => (el.id.startsWith('today-divider') ? 'TODAY' : el.getAttribute('data-test-name')));

  return {
    filterTab: (tab) => context.filterTab(tab, { updateHash: false }),
    desktopVisibleOrder: () => visibleOrder(tbody),
    mobileVisibleOrder: () => visibleOrder(mobileView),
  };
}

describe('/myOutgoings tab sorting and Today divider positioning', () => {
  it('interleaves due-now yearly bills chronologically on active tab and keeps Yearly Bills tab in Jan..Dec order', () => {
    // Today is May 10. Yearly May 3 is due now; Yearly Jan 28 and Yearly Oct 13 are not due now.
    // Even if initial DOM arrives with May 3 interleaved before Jan 28 (server-sorted for active tab),
    // switching to Yearly Bills must restore Jan -> May -> Oct order, and switching back to active must interleave again.
    const harness = createHarness({
      todayDay: 10,
      todayMonth: 5,
      items: [
        { id: 1, name: 'Monthly 2nd', isYearly: false, isDueNow: true, day: 2 },
        { id: 2, name: 'Monthly 15th', isYearly: false, isDueNow: true, day: 15 },
        { id: 3, name: 'Yearly Jan 28', isYearly: true, isDueNow: false, month: 1, day: 28 },
        { id: 4, name: 'Yearly May 3', isYearly: true, isDueNow: true, month: 5, day: 3 },
        { id: 5, name: 'Yearly Oct 13', isYearly: true, isDueNow: false, month: 10, day: 13 },
      ],
    });

    harness.filterTab('active');
    assert.deepEqual(harness.desktopVisibleOrder(), [
      'Monthly 2nd',
      'Yearly May 3',
      'TODAY',
      'Monthly 15th',
    ]);
    assert.deepEqual(harness.mobileVisibleOrder(), [
      'Monthly 2nd',
      'Yearly May 3',
      'TODAY',
      'Monthly 15th',
    ]);

    harness.filterTab('yearly');
    assert.deepEqual(harness.desktopVisibleOrder(), [
      'Yearly Jan 28',
      'Yearly May 3',
      'TODAY',
      'Yearly Oct 13',
    ]);
    assert.deepEqual(harness.mobileVisibleOrder(), [
      'Yearly Jan 28',
      'Yearly May 3',
      'TODAY',
      'Yearly Oct 13',
    ]);

    // Switching back to active restores interleaved order
    harness.filterTab('active');
    assert.deepEqual(harness.desktopVisibleOrder(), [
      'Monthly 2nd',
      'Yearly May 3',
      'TODAY',
      'Monthly 15th',
    ]);
  });

  it('places Today divider past an interleaved due-now yearly bill on All Outgoings tab', () => {
    const harness = createHarness({
      todayDay: 10,
      todayMonth: 12,
      items: [
        { id: 1, name: 'Monthly 2nd', isYearly: false, isDueNow: true, day: 2 },
        { id: 2, name: 'Yearly Dec 3', isYearly: true, isDueNow: true, month: 12, day: 3 },
        { id: 3, name: 'Monthly 15th', isYearly: false, isDueNow: true, day: 15 },
        { id: 4, name: 'Yearly Jan 28', isYearly: true, isDueNow: false, month: 1, day: 28 },
      ],
    });

    harness.filterTab('all');
    assert.deepEqual(harness.desktopVisibleOrder(), [
      'Monthly 2nd',
      'Yearly Dec 3',
      'TODAY',
      'Monthly 15th',
      'Yearly Jan 28',
    ]);
    assert.deepEqual(harness.mobileVisibleOrder(), [
      'Monthly 2nd',
      'Yearly Dec 3',
      'TODAY',
      'Monthly 15th',
      'Yearly Jan 28',
    ]);
  });
});

describe('/myOutgoings Yearly Bills Reserve (i) tooltip direction and contrast', () => {
  it('opens upwards, prevents table overflow clipping, and defines high-contrast dark and light themes', () => {
    const html = fs.readFileSync(TEMPLATE_PATH, 'utf8');
    const styleMatch = html.match(/<style>([\s\S]*?)<\/style>/);
    assert.ok(styleMatch, 'outgoings.html must include a <style> block');
    const css = styleMatch[1];

    // 1. Must open upwards (bottom: calc(100% + ...)), never downwards (top: calc(100% + ...))
    assert.match(css, /\.yearly-tooltip-popover\s*\{[^}]*bottom:\s*calc\(100%\s*\+\s*\d+px\)/);
    assert.match(css, /\.yearly-tooltip-popover\s*\{[^}]*top:\s*auto/);
    assert.doesNotMatch(css, /\.yearly-tooltip-popover\s*\{[^}]*top:\s*calc\(100%/);

    // 2. Must override .w3-table { overflow: hidden } so upward tooltip is never clipped
    assert.match(css, /#outgoings-table\s*\{[^}]*overflow:\s*visible/);

    // 3. Must not rely on undefined CSS vars (--text-color, --text-heading) that broke dark mode legibility
    assert.doesNotMatch(css, /--text-color\b/);
    assert.doesNotMatch(css, /--text-heading\b/);

    // 4. Must define explicit light-mode theme overrides alongside high-contrast dark defaults
    assert.match(css, /:root\[data-theme="light"\]\s+\.yearly-tooltip-popover/);
    assert.match(css, /:root\[data-theme="light"\]\s+\.yearly-tooltip-header/);
    assert.match(css, /:root\[data-theme="light"\]\s+\.yearly-tooltip-item-saving/);
    assert.match(css, /:root\[data-theme="light"\]\s+\.yearly-tooltip-footer-amount/);

    // 5. Tooltip markup must use themed classes rather than low-contrast hardcoded inline colors
    assert.ok(html.includes('class="yearly-tooltip-funded"'), 'Funded label must use themed class');
    assert.ok(html.includes('class="yearly-tooltip-footer-amount"'), 'Footer amount must use themed class');
  });
});
