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

const MONMON_JS_PATH = path.join(ROOT_DIR, 'modules/monmon-rs/public/javascripts/savings-only.js');
const PUBLIC_JS_PATH = path.join(ROOT_DIR, 'public/javascripts/savings-only.js');

function createFakeElement(attrs = {}, children = []) {
  const listeners = {};
  return {
    textContent: '',
    value: attrs.value || '',
    selectedIndex: attrs.selectedIndex ?? 0,
    options: children,
    getAttribute(name) {
      return Object.prototype.hasOwnProperty.call(attrs, name) ? String(attrs[name]) : null;
    },
    setAttribute(name, val) {
      attrs[name] = String(val);
    },
    addEventListener(type, fn) {
      if (!listeners[type]) listeners[type] = [];
      listeners[type].push(fn);
    },
    dispatchEvent(evt) {
      const list = listeners[evt.type] || [];
      for (const fn of list) {
        fn.call(this, evt);
      }
    },
  };
}

function loadSavingsOnly(fakeDoc = null) {
  const src = fs.readFileSync(PUBLIC_JS_PATH, 'utf8');
  const document = fakeDoc || {
    readyState: 'complete',
    getElementById: () => null,
    addEventListener: () => {},
  };
  const windowObj = { document };
  const context = vm.createContext({
    window: windowObj,
    document,
    console,
    Event: class Event {
      constructor(type) {
        this.type = type;
      }
    },
  });
  vm.runInContext(src, context, { filename: 'savings-only.js' });
  return windowObj.MonMonSavingsOnly;
}

describe('savings-only.js runway calculator', () => {
  it('computes 2 months, 14 days and 2027-02-16 for £2,500 pot / £1,000 burn from 2026-12-02', () => {
    const api = loadSavingsOnly();
    const res = api.computeRunway(250000, 100000, '2026-12-02');
    assert.equal(res.status, 'ok');
    assert.equal(res.fullMonths, 2);
    assert.equal(res.remDays, 14);
    assert.equal(res.decimalMonths, '2.5');
    assert.equal(res.estimatedRunoutDate, '2027-02-16');
  });

  it('clamps month-end dates accurately in non-leap and leap years', () => {
    const api = loadSavingsOnly();

    assert.equal(api.addMonthsClamped('2027-01-31', 1), '2027-02-28');
    assert.equal(api.addMonthsClamped('2028-01-31', 1), '2028-02-29');

    const nonLeap = api.computeRunway(150000, 100000, '2027-01-31');
    assert.equal(nonLeap.status, 'ok');
    assert.equal(nonLeap.fullMonths, 1);
    assert.equal(nonLeap.remDays, 14);
    assert.equal(nonLeap.estimatedRunoutDate, '2027-03-14');

    const leap = api.computeRunway(150000, 100000, '2028-01-31');
    assert.equal(leap.status, 'ok');
    assert.equal(leap.fullMonths, 1);
    assert.equal(leap.remDays, 14);
    assert.equal(leap.estimatedRunoutDate, '2028-03-14');
  });

  it('handles zero burn and depleted/negative pots cleanly', () => {
    const api = loadSavingsOnly();

    const noBurn = api.computeRunway(500000, 0, '2026-12-02');
    assert.equal(noBurn.status, 'no_burn');
    assert.equal(noBurn.estimatedRunoutDate, null);

    const depleted = api.computeRunway(0, 100000, '2026-12-02');
    assert.equal(depleted.status, 'depleted');
    assert.equal(depleted.fullMonths, 0);
    assert.equal(depleted.remDays, 0);
    assert.equal(depleted.estimatedRunoutDate, null);
    assert.equal(depleted.milestones.length, 2);
    assert.equal(depleted.milestones[0].label, '£1000.00 more for 1 month');
    assert.equal(depleted.milestones[1].label, '£2000.00 more for 2 months');
    assert.equal(noBurn.milestones.length, 0);

    const negativePot = api.computeRunway(-2500, 100000, '2026-12-02');
    assert.equal(negativePot.status, 'depleted');
    assert.equal(negativePot.fullMonths, 0);
    assert.equal(negativePot.remDays, 0);
  });

  it('formats integer pence to pounds cleanly', () => {
    const api = loadSavingsOnly();
    assert.equal(api.formatPoundsFromPence(21667), '£216.67');
    assert.equal(api.formatPoundsFromPence(0), '£0.00');
    assert.equal(api.formatPoundsFromPence(-1250), '-£12.50');
  });

  it('updates DOM totals, runway, and +1/+2 month milestones live when #savings-only-plan-select changes using exact integer pence', () => {
    const optActive = createFakeElement({ value: 'active_pot', 'data-plan-pence': '50000' });
    const optGruelling = createFakeElement({ value: 'gruelling', 'data-plan-pence': '21667' });

    const selectEl = createFakeElement(
      {
        value: 'active_pot',
        selectedIndex: 0,
        'data-pot-pence': '250000',
        'data-outgoings-pence': '50000',
        'data-reserve-pence': '28333',
        'data-today': '2026-12-02',
      },
      [optActive, optGruelling]
    );

    const els = {
      'savings-only-plan-select': selectEl,
      'runway-months-days': createFakeElement(),
      'runway-decimal-months': createFakeElement(),
      'runway-end-date': createFakeElement(),
      'runway-milestones': createFakeElement(),
      'runway-milestone-1-text': createFakeElement(),
      'runway-milestone-2-text': createFakeElement(),
      'burn-spending-plan': createFakeElement(),
      'burn-monthly-total': createFakeElement(),
    };
    els['runway-milestones'].style = {};

    const fakeDoc = {
      readyState: 'complete',
      getElementById: (id) => els[id] || null,
      addEventListener: () => {},
    };

    const api = loadSavingsOnly(fakeDoc);
    api.initSavingsOnlyPage();

    // Initial state (active_pot: 50000 + 50000 + 28333 = 128333 pence = £1283.33; pot 250000 -> 1 full month)
    // +1 month (2 months): 2*128333 - 250000 = 6666 (£66.66); +2 months (3 months): 3*128333 - 250000 = 134999 (£1349.99)
    assert.equal(els['burn-spending-plan'].textContent, '£500.00');
    assert.equal(els['burn-monthly-total'].textContent, '£1283.33');
    assert.equal(els['runway-milestones'].style.display, 'flex');
    assert.equal(els['runway-milestone-1-text'].textContent, '£66.66 more for 2 months');
    assert.equal(els['runway-milestone-2-text'].textContent, '£1349.99 more for 3 months');

    // Switch to gruelling: 21667 + 50000 + 28333 = 100000 pence = £1000.00 exactly!
    // Pot 250000 / 100000 on 2026-12-02 -> 2 months, 14 days, 2.5 months, Est. until 16 Feb 2027
    // +1 month (3 months): £500.00; +2 months (4 months): £1500.00
    selectEl.value = 'gruelling';
    selectEl.selectedIndex = 1;
    selectEl.dispatchEvent({ type: 'change' });

    assert.equal(els['burn-spending-plan'].textContent, '£216.67');
    assert.equal(els['burn-monthly-total'].textContent, '£1000.00');
    assert.equal(els['runway-months-days'].textContent, '2 months, 14 days');
    assert.equal(els['runway-decimal-months'].textContent, '2.5 months');
    assert.equal(els['runway-end-date'].textContent, 'Est. until 16 Feb 2027');
    assert.equal(els['runway-milestone-1-text'].textContent, '£500.00 more for 3 months');
    assert.equal(els['runway-milestone-2-text'].textContent, '£1500.00 more for 4 months');
  });

  it('mirrors savings-only.js identically between public and modules/monmon-rs/public', () => {
    const publicSrc = fs.readFileSync(PUBLIC_JS_PATH, 'utf8');
    const monmonSrc = fs.readFileSync(MONMON_JS_PATH, 'utf8');
    assert.equal(publicSrc, monmonSrc);
  });
});
