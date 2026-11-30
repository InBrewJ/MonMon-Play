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

const MONMON_DISCO_PATH = path.join(ROOT_DIR, 'modules/monmon-rs/public/javascripts/disco.js');
const PUBLIC_DISCO_PATH = path.join(ROOT_DIR, 'public/javascripts/disco.js');

function loadDiscoExports() {
  const src = fs.readFileSync(MONMON_DISCO_PATH, 'utf8');
  const mod = { exports: {} };
  const context = vm.createContext({
    module: mod,
    exports: mod.exports,
    URLSearchParams,
    console,
  });
  vm.runInContext(src, context, { filename: 'disco.js' });
  return mod.exports;
}

describe('disco.js Payday Disco Mode activation and persistent dismissal', () => {
  it('keeps public/javascripts/disco.js and modules/monmon-rs/public/javascripts/disco.js byte-identical', () => {
    const a = fs.readFileSync(MONMON_DISCO_PATH, 'utf8');
    const b = fs.readFileSync(PUBLIC_DISCO_PATH, 'utf8');
    assert.equal(a, b);
  });

  it('activates on payday when never dismissed', () => {
    const disco = loadDiscoExports();
    const active = disco.shouldActivateDiscoState(
      { isPayday: true, paydayDate: '2026-11-30', dangerDay: '28th' },
      '',
      null
    );
    assert.equal(active, true);
  });

  it('stays dismissed on the same payday after tap, and automatically re-activates on next payday', () => {
    const disco = loadDiscoExports();
    const mem = new Map();
    const fakeStorage = {
      getItem: (k) => (mem.has(k) ? mem.get(k) : null),
      setItem: (k, v) => mem.set(k, String(v)),
    };

    // Dismiss on 2026-11-30 payday
    disco.saveDismissedPayday('2026-11-30', fakeStorage);

    // Reloading on 2026-11-30 keeps disco dismissed
    assert.equal(
      disco.shouldActivateDiscoState(
        { isPayday: true, paydayDate: '2026-11-30', dangerDay: '28th' },
        '',
        disco.getDismissedPayday(fakeStorage)
      ),
      false
    );

    // Non-payday Dec 1 stays inactive
    assert.equal(
      disco.shouldActivateDiscoState(
        { isPayday: false, paydayDate: '2026-11-30', dangerDay: '28th' },
        '',
        disco.getDismissedPayday(fakeStorage)
      ),
      false
    );

    // Next payday (2026-12-31) arrives -> re-activates automatically!
    assert.equal(
      disco.shouldActivateDiscoState(
        { isPayday: true, paydayDate: '2026-12-31', dangerDay: '26th' },
        '',
        disco.getDismissedPayday(fakeStorage)
      ),
      true
    );
  });

  it('honors ?disco=true and ?disco=false URL overrides', () => {
    const disco = loadDiscoExports();
    assert.equal(
      disco.shouldActivateDiscoState(
        { isPayday: false, paydayDate: '2026-11-30', dangerDay: '28th' },
        '?disco=true',
        '2026-11-30'
      ),
      true
    );
    assert.equal(
      disco.shouldActivateDiscoState(
        { isPayday: true, paydayDate: '2026-12-31', dangerDay: '26th' },
        '?disco=false',
        null
      ),
      false
    );
  });
});
