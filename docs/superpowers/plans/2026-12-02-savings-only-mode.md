# Savings Only & Living Off Savings Mode Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a `/savingsOnly` runway calculator page strictly for non-earmarked `SHORT_TERM_SAVINGS` accounts and a top-level "Living off savings" mode in `/settings` that non-destructively pauses current incomings, synthesises `spending plan + recurring outgoings + Yearly Bills Reserve` on a chosen working-day-anchored calendar payday, and shows a persistent months-and-days runway reminder across MonMon until deactivated.

**Architecture:** Persist `living_off_savings`, `living_off_savings_payday`, and `living_off_savings_plan_key` on `user_access`. Introduce a single domain/resolver module `modules/monmon-rs/src/savings_only.rs` that queries non-earmarked `SHORT_TERM_SAVINGS` balances via PostgreSQL `LATERAL`, resolves selectable Spending Plans non-destructively (without mutating `pot`), computes calendar-stepped runway projections in integer `Pence`, and exposes `resolve_effective_income_context` / `resolve_effective_nominal_payday` to all income/payday consumers. Hydrate the persistent onscreen banner in `nav_header.html` via `GET /api/savingsOnly/status` with a user-keyed `sessionStorage` instant-paint cache.

**Tech Stack:** Rust (Axum, SQLx, PostgreSQL, Askama, Chrono), plain JavaScript (`.js` in `public/javascripts/` mirrored to `modules/monmon-rs/public/javascripts/`), Node `node:test` (`vm` unit tests & HTTP contract tests), Playwright (Desktop + Mobile Chromium).

**Spec:** [docs/superpowers/specs/2026-12-02-savings-only-mode-design.md](../specs/2026-12-02-savings-only-mode-design.md)

## Global Constraints

- **Strictly `SHORT_TERM_SAVINGS` only:** Pot queries filter `UPPER(a.type) = 'SHORT_TERM_SAVINGS'` and auto-exclude `user_access.yearly_bills_account_id` and active `MONTHLY` `pot_accounts`. Exclude `LONG_TERM_SAVINGS`, `PENSION`, `INVESTMENT`, `DEBIT_SHARED_BILLS`, `CURRENT`/`DEBIT`, `CREDIT`, `LOAN`, `MORTGAGE`, and legacy `'SAVINGS'`.
- **Non-destructive:** Never modify, archive, or delete rows in `incoming`, `pot`, or `savings_plan` when activating or deactivating Living off Savings.
- **Exact money math:** Server-side calculations use `crate::money::Pence`; client-side live calculations use integer pence.
- **PostgreSQL first:** Aggregate latest balances directly in PostgreSQL (`LATERAL`) rather than pulling full balance history into Rust.
- **Plain JS only:** No CoffeeScript, no external JS frameworks. Mirror every JS/CSS file edited in `public/` to `modules/monmon-rs/public/`.
- **Mobile UX primitives:** Use `spog-deck` swipe-able cards with dot headings for mobile summary cards, Stacked Action Card layout for mobile tables, and "At a Glance" upfront hierarchy.
- **Commit convention:** Prefix commit messages with `[agy]`. Never run deploy scripts.

## Review Focus

1. **Month-end clamping, leap years, and large-pot overflow in runway math:** E.g., `today = 2027-01-31` with `full_months = 1` must clamp to `2027-02-28` (`days_in_partial_month = 28`), `2028-01-31` must clamp to `2028-02-29` (`days_in_partial_month = 29`), and a 200-month pot must compute `rem_days` via `i128` without integer overflow (pinned in Task 1 & Task 2).
2. **Deleted/archived custom spending plan referenced by `living_off_savings_plan_key`:** If `custom:999` no longer exists or is archived, the resolver must fall back gracefully to `active_pot` (or `£0.00` if no active pot) without erroring or returning HTTP 500 (pinned in Task 1).
3. **Negative or empty `SHORT_TERM_SAVINGS` accounts:** Negative balances floor total pot at `£0.00`, runway reports `Depleted` (`0 months, 0 days`), and Transfer Window falls back to `"Short-Term Savings Pot"` with `£0.00` balance and surfaces a shortfall alert rather than dividing by zero (pinned in Task 1 & Task 6).
4. **All `SHORT_TERM_SAVINGS` accounts are earmarked (`yearly_bills_account_id` or active Monthly Pot):** Pot totals `£0.00`, the earmarked accounts appear with explicit exclusion reasons on `/savingsOnly`, and Transfer Window must NOT pick an earmarked account as the drawdown source (pinned in Task 1 & Task 6).
5. **Stale `sessionStorage` banner after deactivation, user switch, or Time Travel:** Turning off Living off Savings, switching users/logging out, or activating Time Travel must hide `#monmon-living-off-savings-banner`, remove `body.living-off-savings-mode`, and never flash stale data (pinned in Task 4).

---

### Task 1: Database Migration & Core `savings_only.rs` Domain Engine

**Files:**
- Modify: `modules/monmon-rs/src/db.rs:12-25`
- Modify: `db/schema.sql:655-670`
- Create: `modules/monmon-rs/src/savings_only.rs`
- Modify: `modules/monmon-rs/src/main.rs:1-30` (register `mod savings_only;`)

**Interfaces:**
- Consumes: `crate::money::Pence`, `crate::anchoring::get_actual_payday_date`, `crate::models::total_monthly_recurring_outgoings`, `crate::db::{list_incomings_as_of, list_outgoings_as_of, load_user_yearly_bills_reserve}`, `crate::pot::{parse_sections_json, parse_sections_total_pence}`
- Produces (in `crate::savings_only`):
  - `pub const GRUELLING_TOTAL_PENCE: i64 = 21667;`
  - `pub struct LivingOffSavingsSettings { pub enabled: bool, pub payday: i32, pub plan_key: String }`
  - `pub enum RunwayStatus { Ok, Depleted, NoBurn }`
  - `pub struct RunwayProjection { pub pot: Pence, pub monthly_burn: Pence, pub full_months: i64, pub rem_days: i64, pub decimal_months: f64, pub estimated_runout_date: Option<NaiveDate>, pub status: RunwayStatus }`
  - `pub struct SavingsOnlyAccountDto { pub id: i64, pub name: String, pub nickname: Option<String>, pub latest_balance: Pence, pub latest_balance_timestamp: Option<i64>, pub time_ago: String, pub excluded_reason: Option<String> }`
  - `pub struct SpendingPlanOptionDto { pub key: String, pub name: String, pub total: Pence, pub sections: Vec<(String, Pence, Option<i64>)>, pub source: String }`
  - `pub struct EffectiveIncomeContext { pub is_living_off_savings: bool, pub savings_plan_paused: bool, pub nominal_payday: i32, pub incoming_total: Pence, pub recurring_outgoings: Pence, pub yearly_bills_reserve: Pence, pub spending_plan_total: Pence, pub selected_plan: Option<SpendingPlanOptionDto>, pub short_term_savings_pot: Pence, pub runway: RunwayProjection, pub settings: LivingOffSavingsSettings }`
  - `pub fn add_months_clamped(date: NaiveDate, months: i64) -> NaiveDate`
  - `pub fn compute_runway_projection(pot: Pence, monthly_burn: Pence, today: NaiveDate) -> RunwayProjection`
  - `pub fn filter_savings_only_accounts(accounts: Vec<RawSavingsAccount>, yearly_bills_account_id: Option<i64>, active_pot_account_ids: &HashSet<i64>) -> (Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence)`
  - `pub fn resolve_plan_option_by_key<'a>(options: &'a [SpendingPlanOptionDto], key: &str) -> Option<&'a SpendingPlanOptionDto>`
  - `pub fn normalize_plan_key(raw: Option<&str>) -> String`
  - `pub fn clamp_payday(day: i32) -> i32`
  - `pub async fn load_living_off_savings_settings(pool: &PgPool, user_id: &str) -> LivingOffSavingsSettings`
  - `pub async fn save_living_off_savings_settings(pool: &PgPool, user_id: &str, settings: &LivingOffSavingsSettings) -> Result<(), sqlx::Error>`
  - `pub async fn load_savings_only_accounts(pool: &PgPool, user_id: &str) -> Result<(Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence), sqlx::Error>`
  - `pub async fn load_spending_plan_options(pool: &PgPool, user_id: &str) -> Result<Vec<SpendingPlanOptionDto>, sqlx::Error>`
  - `pub async fn resolve_effective_income_context(pool: &PgPool, user_id: &str, as_of: Option<NaiveDate>) -> Result<EffectiveIncomeContext, sqlx::Error>`
  - `pub async fn resolve_effective_nominal_payday(pool: &PgPool, user_id: &str, as_of: Option<NaiveDate>) -> i32`

- [ ] **Step 1: Add schema columns to `db.rs` and `db/schema.sql`**
  - In `modules/monmon-rs/src/db.rs` inside `run_schema_migrations`, add three idempotent `ALTER TABLE user_access ADD COLUMN IF NOT EXISTS` statements:
    - `living_off_savings BOOLEAN NOT NULL DEFAULT FALSE`
    - `living_off_savings_payday INTEGER NOT NULL DEFAULT 1`
    - `living_off_savings_plan_key VARCHAR(64) NOT NULL DEFAULT 'active_pot'`
  - Add the same three columns to `CREATE TABLE public.user_access` in `db/schema.sql`.

- [ ] **Step 2: Write failing unit tests in `modules/monmon-rs/src/savings_only.rs`**
  Register `mod savings_only;` in `modules/monmon-rs/src/main.rs` and create `modules/monmon-rs/src/savings_only.rs` with stubbed functions and unit tests asserting:
  - `test_runway_exact_and_partial_months`: `pot = £2500.00`, `burn = £1000.00`, `today = 2026-12-02` → `full_months = 2`, `rem_days = 14`, `decimal_months = 2.5`, `estimated_runout_date = Some(2027-02-16)`, `status = RunwayStatus::Ok`.
  - `test_runway_month_end_clamping_and_leap_year` *(Review Focus #1)*:
    - `today = 2027-01-31`, `pot = £1500.00`, `burn = £1000.00` → `full_months = 1`, `anchor = 2027-02-28`, `next = 2027-03-28` (`28` days), `rem_days = 14`, `estimated_runout_date = Some(2027-03-14)`.
    - `today = 2028-01-31`, `pot = £1500.00`, `burn = £1000.00` → `anchor = 2028-02-29`, `next = 2028-03-29` (`29` days), `rem_days = 14`, `estimated_runout_date = Some(2028-03-14)`.
    - Large pot (`£500,000.00` / `£1,000.00` burn = 500 months) computes without panic or overflow.
  - `test_runway_zero_burn_and_depleted_pot` *(Review Focus #3)*:
    - `pot = £5000.00`, `burn = £0.00` → `status = RunwayStatus::NoBurn`, `estimated_runout_date = None`.
    - `pot = £0.00` or negative `Pence(-5000)`, `burn = £1000.00` → `status = RunwayStatus::Depleted`, `full_months = 0`, `rem_days = 0`, `pot = £0.00`.
  - `test_filter_accounts_strict_short_term_and_earmarked_exclusions` *(Review Focus #3 & #4)*:
    - Includes only `SHORT_TERM_SAVINGS` not in `yearly_bills_account_id` and not in `active_pot_account_ids`.
    - Excludes `LONG_TERM_SAVINGS`, `PENSION`, `INVESTMENT`, `DEBIT_SHARED_BILLS`, `CURRENT`, `DEBIT`, `CREDIT`, `LOAN`, `MORTGAGE`, and legacy `'SAVINGS'`.
    - `SHORT_TERM_SAVINGS` matching `yearly_bills_account_id` appears in excluded list with reason `"Yearly Bills Reserve"`; matching `active_pot_account_ids` appears with `"Active Monthly Pot"`.
    - When all `SHORT_TERM_SAVINGS` accounts are earmarked, included list is empty and pot is `Pence::ZERO`.
    - Negative balance on an included `SHORT_TERM_SAVINGS` account floors the summed pot at `Pence::ZERO`.
  - `test_resolve_plan_option_missing_custom_falls_back_to_active_pot` *(Review Focus #2)*:
    - Requesting `"custom:999"` when only `"active_pot"` and `"gruelling"` exist returns `"active_pot"` (or `None` if options empty).
    - `normalize_plan_key` accepts `"active_pot"`, `"gruelling"`, `"custom:<positive_i64>"`, and falls back to `"active_pot"` for anything else.
    - `clamp_payday(0) == 1`, `clamp_payday(35) == 31`, `clamp_payday(15) == 15`.

- [ ] **Step 3: Run tests to verify they fail**
  Run: `cd modules/monmon-rs && cargo test savings_only::tests`
  Expected: FAIL (unimplemented stubs).

- [ ] **Step 4: Implement pure logic and PostgreSQL loaders in `modules/monmon-rs/src/savings_only.rs`**
  - Implement `add_months_clamped` using `crate::anchoring::days_in_month` and `i64` year/month arithmetic.
  - Implement `compute_runway_projection` using `i128` for `(rem_pence as i128 * days_in_partial_month as i128) / burn_pence as i128` to prevent overflow.
  - Implement `load_savings_only_accounts` using a single PostgreSQL `LATERAL` query selecting non-archived `UPPER(a.type) = 'SHORT_TERM_SAVINGS'` accounts with latest non-archived balance + timestamp, plus queries for `user_access.yearly_bills_account_id` and active `MONTHLY` `pot_accounts`, then delegating to `filter_savings_only_accounts`.
  - Implement `load_spending_plan_options` returning: active Monthly Pot plan (key `"active_pot"`, if an active pot exists — total from `parse_sections_total_pence`), each non-archived `custom_spending_plan` row (key `"custom:{id}"`), and built-in `"gruelling"` (`£216.67`, single `("Food", Pence::from_pence(21667), None)` section).
  - Implement `resolve_effective_income_context(pool, user_id, as_of)`:
    - If `as_of.is_some()` or `!settings.enabled`: loads normal `list_incomings_as_of`, computes normal `incoming_total` and `nominal_payday` (first `payday = true` incoming, fallback `25`), sets `is_living_off_savings = false`, `savings_plan_paused = false`.
    - If `as_of.is_none()` and `settings.enabled`: uses `nominal_payday = clamp_payday(settings.payday)`, loads active outgoings (`total_monthly_recurring_outgoings`) and `load_user_yearly_bills_reserve` against `nominal_payday`, resolves `selected_plan` via `resolve_plan_option_by_key`, sets `incoming_total = spending_plan_total + recurring_outgoings + yearly_bills_reserve`, `is_living_off_savings = true`, `savings_plan_paused = true`, and computes `short_term_savings_pot` + `runway`.
  - Implement `resolve_effective_nominal_payday(pool, user_id, as_of)` (reads `living_off_savings` + `living_off_savings_payday` when `as_of.is_none()`, otherwise falls back to DB `incoming` payday with default `25`).

- [ ] **Step 5: Run Rust tests to verify they pass**
  Run: `cd modules/monmon-rs && cargo test savings_only::tests`
  Expected: PASS (all unit tests green).

- [ ] **Step 6: Commit**
  ```bash
  git add db/schema.sql modules/monmon-rs/src/db.rs modules/monmon-rs/src/savings_only.rs modules/monmon-rs/src/main.rs
  git commit -m "[agy] Add savings_only schema migration, runway math, and effective income resolver"
  ```

---

### Task 2: `/savingsOnly` Page, JSON APIs, & Live Plain-JS Calculator

**Files:**
- Modify: `modules/monmon-rs/src/savings_only.rs` (add `SavingsOnlyTemplate`, `get_savings_only_page`, `get_savings_only_api`, `get_savings_only_status_api`)
- Create: `modules/monmon-rs/templates/savings_only.html`
- Create: `public/javascripts/savings-only.js`
- Create: `modules/monmon-rs/public/javascripts/savings-only.js` (mirror)
- Modify: `modules/monmon-rs/src/main.rs:595-610` (register `/savingsOnly`, `/api/savingsOnly`, `/api/savingsOnly/status`)
- Test: `modules/tests-contract/savings-only.unit.test.mjs`

**Interfaces:**
- Consumes (from Task 1): `load_living_off_savings_settings`, `load_savings_only_accounts`, `load_spending_plan_options`, `resolve_plan_option_by_key`, `compute_runway_projection`, `resolve_effective_income_context`, `GRUELLING_TOTAL_PENCE`
- Produces:
  - HTTP `GET /savingsOnly` (query `?plan=<key>` optional; redirects unauthenticated users via `crate::landing::auth_redirect(Some("/savingsOnly"))`)
  - HTTP `GET /api/savingsOnly` (JSON snapshot of pot, accounts, excluded accounts, spending plans, burn breakdown, runway)
  - HTTP `GET /api/savingsOnly/status` (compact JSON for global banner: `{ enabled, userId, payday, anchoredPaydayDate, potPence, monthlyBurnPence, fullMonths, remDays, decimalMonths, estimatedRunoutDate, status, spendingPlanName }`)
  - JS module `window.MonMonSavingsOnly` in `public/javascripts/savings-only.js` exporting `addMonthsClamped`, `computeRunway`, `formatPoundsFromPence`, `initSavingsOnlyPage`

- [ ] **Step 1: Write failing JS unit tests in `modules/tests-contract/savings-only.unit.test.mjs`**
  Test using Node `vm` (matching `monthly-pot.unit.test.mjs` style):
  - `computeRunway(250000, 100000, '2026-12-02')` → `{ status: 'ok', fullMonths: 2, remDays: 14, decimalMonths: '2.5', estimatedRunoutDate: '2027-02-16' }`.
  - Month-end & leap-year clamping *(Review Focus #1)*:
    - `computeRunway(150000, 100000, '2027-01-31')` → `fullMonths: 1, remDays: 14, estimatedRunoutDate: '2027-03-14'`.
    - `computeRunway(150000, 100000, '2028-01-31')` → `fullMonths: 1, remDays: 14, estimatedRunoutDate: '2028-03-14'`.
  - Zero burn (`computeRunway(500000, 0, '2026-12-02')`) → `{ status: 'no_burn' }`; Depleted (`computeRunway(0, 100000, '2026-12-02')`) → `{ status: 'depleted', fullMonths: 0, remDays: 0 }`.
  - Switching the `<select id="savings-only-plan-select">` updates `#runway-months-days`, `#runway-decimal-months`, `#runway-end-date`, `#burn-spending-plan`, and `#burn-monthly-total` in DOM using exact integer pence.

- [ ] **Step 2: Run JS unit test to verify it fails**
  Run: `node --test modules/tests-contract/savings-only.unit.test.mjs`
  Expected: FAIL (missing `public/javascripts/savings-only.js`).

- [ ] **Step 3: Implement `public/javascripts/savings-only.js` (and mirror to `modules/monmon-rs/public/javascripts/savings-only.js`)**
  Implement integer-pence runway calculator matching Rust's `compute_runway_projection` 1:1, plus DOM event listener on `#savings-only-plan-select` reading `data-plan-pence` / `data-pot-pence` / `data-outgoings-pence` / `data-reserve-pence` / `data-today` attributes.

- [ ] **Step 4: Run JS unit test to verify it passes**
  Run: `node --test modules/tests-contract/savings-only.unit.test.mjs`
  Expected: PASS.

- [ ] **Step 5: Implement `savings_only.html`, HTTP handlers in `savings_only.rs`, and routes in `main.rs`**
  - In `modules/monmon-rs/templates/savings_only.html`:
    - "At a Glance" upfront hierarchy wrapped in `spog-deck` swipe-able mobile cards (with dot headings):
      1. **Card 1 — Runway Headline:** `#runway-months-days` (e.g. `8 months, 14 days`), `#runway-decimal-months` (`8.5 months`), `#runway-end-date` (`Est. until 16 Aug 2027`), and Living off Savings mode status pill + link to `/settings#living-off-savings`.
      2. **Card 2 — Savings Only Income Pot:** Total `£X.XX` (`#savings-only-pot-total`), count of included `SHORT_TERM_SAVINGS` accounts, and note of excluded types (`LONG_TERM_SAVINGS`, pensions, investments, shared bills, earmarked accounts).
      3. **Card 3 — Monthly Burn & Spending Plan Selector:** `<select id="savings-only-plan-select">` listing active Monthly Pot, saved custom presets, and `Gruelling (£216.67/mo)`, plus breakdown rows: Spending Plan (`#burn-spending-plan`), Recurring Outgoings, Yearly Bills Reserve, and Total Monthly Burn (`#burn-monthly-total`).
    - Below the deck: **Contributing Short-Term Savings Accounts** (desktop `w3-table` + mobile **Stacked Action Card** `.mobile-cards-view` with link to `/myBalances` and `/myAccounts`), plus a collapsible/clear section showing any auto-excluded earmarked `SHORT_TERM_SAVINGS` accounts with their reason badge (`Yearly Bills Reserve` / `Active Monthly Pot`).
    - Load `/assets/javascripts/savings-only.{{ crate::BUILD_HASH }}.js`.
  - In `modules/monmon-rs/src/savings_only.rs`, add `get_savings_only_page`, `get_savings_only_api`, and `get_savings_only_status_api`.
  - Register `.route("/savingsOnly", get(savings_only::get_savings_only_page))`, `.route("/api/savingsOnly", get(savings_only::get_savings_only_api))`, and `.route("/api/savingsOnly/status", get(savings_only::get_savings_only_status_api))` in `modules/monmon-rs/src/main.rs`.

- [ ] **Step 6: Verify Rust builds and unit tests pass**
  Run: `cd modules/monmon-rs && cargo test`
  Expected: PASS (compiles cleanly with Askama template validation, all tests pass).

- [ ] **Step 7: Commit**
  ```bash
  git add modules/monmon-rs/src/savings_only.rs modules/monmon-rs/src/main.rs modules/monmon-rs/templates/savings_only.html public/javascripts/savings-only.js modules/monmon-rs/public/javascripts/savings-only.js modules/tests-contract/savings-only.unit.test.mjs
  git commit -m "[agy] Add /savingsOnly runway page, JSON status APIs, and live calculator"
  ```

---

### Task 3: `/settings` Living Off Savings Card & Persistence Endpoint

**Files:**
- Modify: `modules/monmon-rs/src/admin.rs:114-330`
- Modify: `modules/monmon-rs/templates/settings.html:100-165`
- Modify: `modules/monmon-rs/src/main.rs:400-410`

**Interfaces:**
- Consumes (from Task 1): `LivingOffSavingsSettings`, `SpendingPlanOptionDto`, `load_living_off_savings_settings`, `save_living_off_savings_settings`, `load_spending_plan_options`, `clamp_payday`, `normalize_plan_key`, `crate::anchoring::get_actual_payday_date`
- Produces:
  - `POST /settings/livingOffSavings` accepting `LivingOffSavingsForm { living_off_savings: Option<String>, living_off_savings_payday: Option<String>, living_off_savings_plan_key: Option<String> }`
  - `pub fn parse_living_off_savings_form(form: &LivingOffSavingsForm) -> LivingOffSavingsSettings`

- [ ] **Step 1: Write failing unit tests in `modules/monmon-rs/src/admin.rs`**
  Add tests for `parse_living_off_savings_form`:
  - Checkbox checked (`Some("on")` or `Some("true")`) → `enabled = true`; absent (`None`) → `enabled = false`.
  - Payday clamping: `"31"` → `31`, `"0"` → `1`, `"99"` → `31`, `"abc"` / `None` → `1`.
  - Plan key validation: `"custom:12"` → `"custom:12"`, `"gruelling"` → `"gruelling"`, `"invalid"` → `"active_pot"`.

- [ ] **Step 2: Run test to verify it fails**
  Run: `cd modules/monmon-rs && cargo test admin::tests::test_parse_living_off_savings_form`
  Expected: FAIL (`parse_living_off_savings_form` not defined).

- [ ] **Step 3: Implement `LivingOffSavingsForm`, `parse_living_off_savings_form`, `post_living_off_savings`, and extend `SettingsTemplate` + `settings.html`**
  - In `modules/monmon-rs/src/admin.rs`:
    - Add `living_off_savings: LivingOffSavingsSettings`, `living_off_savings_anchored_preview: String`, `spending_plan_options: Vec<SpendingPlanOptionDto>`, `savings_only_pot_formatted: String`, `savings_only_runway_summary: String` to `SettingsTemplate`.
    - In `get_settings`, load settings, spending plan options, anchored next payday preview (via `find_next_payday_date` / `get_actual_payday_date`), and current pot/runway summary.
    - Implement `post_living_off_savings`: saves settings via `save_living_off_savings_settings`, clears `crate::ed::clear_ed_cache(&user_id)`, redirects to `/settings#living-off-savings-card`.
  - In `modules/monmon-rs/templates/settings.html`:
    - Add `#living-off-savings-card` (with `id="living-off-savings"` anchor) prominently above Regional & Retirement Preferences:
      - Status badge (`ACTIVE` vs `OFF`) and quick link to `/savingsOnly`.
      - Form posting to `/settings/livingOffSavings` with:
        - Checkbox `#living-off-savings-toggle` (`name="living_off_savings"`)
        - Payday input `#living-off-savings-payday` (`type="number" min="1" max="31" name="living_off_savings_payday"`) with note that weekends/bank holidays anchor back to the preceding working day + next anchored date preview
        - Spending Plan `<select id="living-off-savings-plan-key" name="living_off_savings_plan_key">` populated from `spending_plan_options`
        - Submit button (`Save Living off Savings Mode`) that clears `sessionStorage` `monmon_los_status_*` before submit so the banner updates immediately on reload.
      - Plain-language note explaining that real incomings & Savings Plan items are paused non-destructively and restored immediately on deactivation.
  - Register `.route("/settings/livingOffSavings", post(admin::post_living_off_savings))` in `modules/monmon-rs/src/main.rs`.

- [ ] **Step 4: Run Rust tests to verify they pass**
  Run: `cd modules/monmon-rs && cargo test admin::tests`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add modules/monmon-rs/src/admin.rs modules/monmon-rs/templates/settings.html modules/monmon-rs/src/main.rs
  git commit -m "[agy] Add Living off Savings mode controls to /settings"
  ```

---

### Task 4: Persistent Onscreen Runway Banner, Navigation Links, & Offline Handling

**Files:**
- Modify: `modules/monmon-rs/templates/nav_header.html:450-565,640-685,720-740`
- Modify: `modules/monmon-rs/templates/nav_scripts.html:35-45`
- Create: `public/javascripts/savings-only-banner.js`
- Create: `modules/monmon-rs/public/javascripts/savings-only-banner.js` (mirror)
- Modify: `public/javascripts/offline-mode.js:15-40` (+ logout cache clear section)
- Modify: `modules/monmon-rs/public/javascripts/offline-mode.js` (mirror)
- Test: `modules/tests-contract/savings-only-banner.unit.test.mjs`

**Interfaces:**
- Consumes: `GET /api/savingsOnly/status` (from Task 2)
- Produces:
  - DOM `#monmon-living-off-savings-banner` (sticky global banner in `nav_header.html`) and `body.living-off-savings-mode` CSS class
  - `window.MonMonLivingOffSavingsBanner` with `applyBannerState`, `clearCache`, `refreshBanner`

- [ ] **Step 1: Write failing JS unit tests in `modules/tests-contract/savings-only-banner.unit.test.mjs`** *(pins Review Focus #5)*
  Test with mocked DOM, `document.cookie`, `sessionStorage`, and `fetch`:
  - Active status (`{ enabled: true, userId: 'u1', fullMonths: 6, remDays: 12, potPence: 1250000, monthlyBurnPence: 195000, status: 'ok' }`) shows `#monmon-living-off-savings-banner`, sets `#los-banner-runway` to `"6 months, 12 days remaining"`, sets `#los-banner-summary` to `"£12,500.00 pot · £1,950.00/mo"`, and adds `living-off-savings-mode` to `document.body.classList`.
  - Deactivated status (`{ enabled: false, userId: 'u1' }`) hides `#monmon-living-off-savings-banner`, removes `living-off-savings-mode` from `document.body.classList`, and removes cached entry.
  - Time Travel active (`monmon_time_travel=2026-06-01` cookie present) suppresses `#monmon-living-off-savings-banner` and removes `living-off-savings-mode` even when cached/API `enabled: true`.
  - User switch isolation: cached entry under `monmon_los_status_u1` is NOT applied when cookie `user_id=u2`.
  - Offline / failed `fetch` keeps the valid cached banner visible rather than hiding it, while a deactivated response (`enabled: false`) clears it.
  - `clearCache()` removes all `monmon_los_status_*` keys from `sessionStorage`.

- [ ] **Step 2: Run JS unit test to verify it fails**
  Run: `node --test modules/tests-contract/savings-only-banner.unit.test.mjs`
  Expected: FAIL (missing `public/javascripts/savings-only-banner.js`).

- [ ] **Step 3: Implement `savings-only-banner.js`, update `nav_header.html`, `nav_scripts.html`, and `offline-mode.js`**
  - Create `public/javascripts/savings-only-banner.js` (and mirror to `modules/monmon-rs/public/javascripts/savings-only-banner.js`).
  - In `modules/monmon-rs/templates/nav_header.html`:
    - Add `#monmon-living-off-savings-banner` right below `#monmon-time-travel-banner` with badge (`LIVING OFF SAVINGS`), `#los-banner-runway`, `#los-banner-summary`, links to `/savingsOnly` (`Runway`) and `/settings#living-off-savings` (`Settings`), and responsive CSS (including `body.living-off-savings-mode` subtle accent border).
    - Add `['/savingsonly', 'Savings Only', 'fas fa-hourglass-half']` to breadcrumb map, add `<li class="drawer-crumb"><a href="/savingsOnly"><i class="fas fa-hourglass-half"></i> Savings Only</a></li>` under **Plans** group in the drawer, and add page-loader text for `savingsonly`.
  - In `modules/monmon-rs/templates/nav_scripts.html`, include `/assets/javascripts/savings-only-banner.{{ crate::BUILD_HASH }}.js`.
  - In `public/javascripts/offline-mode.js` (and mirror), add `'/savingsOnly'` to `PREWARM_URLS` and invoke `window.MonMonLivingOffSavingsBanner && window.MonMonLivingOffSavingsBanner.clearCache()` during logout purge.

- [ ] **Step 4: Run JS unit tests (new + existing offline tests) to verify they pass**
  Run: `node --test modules/tests-contract/savings-only-banner.unit.test.mjs modules/tests-contract/offline-mode.unit.test.mjs`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add modules/monmon-rs/templates/nav_header.html modules/monmon-rs/templates/nav_scripts.html public/javascripts/savings-only-banner.js modules/monmon-rs/public/javascripts/savings-only-banner.js public/javascripts/offline-mode.js modules/monmon-rs/public/javascripts/offline-mode.js modules/tests-contract/savings-only-banner.unit.test.mjs
  git commit -m "[agy] Add persistent Living off Savings runway banner and navigation links"
  ```

---

### Task 5: Wire Living Off Savings Resolver into SPOG, `/myIncomings`, and `/savingsPlan`

**Files:**
- Modify: `modules/monmon-rs/src/spog.rs:62-110,558-735,1076-1284`
- Modify: `modules/monmon-rs/templates/spog.html` (income label & paused savings notice when `living_off_savings_active`)
- Modify: `modules/monmon-rs/src/management.rs:205-235,1028-1135`
- Modify: `modules/monmon-rs/templates/incomings.html:10-135`
- Modify: `modules/monmon-rs/src/savings_plan.rs:47-150,655-756`
- Modify: `modules/monmon-rs/templates/savings_plan.html:12-105`

**Interfaces:**
- Consumes (from Task 1): `resolve_effective_income_context`, `EffectiveIncomeContext`, `SpendingPlanOptionDto`
- Produces:
  - `SpogMetrics.living_off_savings_active: bool` (serde default `false` for backward compatibility)
  - `SavingsPlanDto.living_off_savings_active: bool` (serde default `false`)
  - `LivingOffSavingsIncomingBannerDto` rendered on `/myIncomings` when active
  - Pure helper `pub fn apply_living_off_savings_to_savings_plan_dto(dto: &mut SavingsPlanDto, spending_plan_total: f32)` in `savings_plan.rs`

- [ ] **Step 1: Write failing unit tests in `spog.rs` and `savings_plan.rs`**
  - In `modules/monmon-rs/src/spog.rs`:
    - `test_spog_surplus_in_living_off_savings_equals_spending_plan`: with `spending_plan = £800.00`, `outgoings = £1200.00`, `yearly_reserve = £150.00`, `incoming_total = £2150.00`, `savings_plan_cost = £0.00` → `surplus == £800.00` (`compute_spog_surplus_and_baselines`).
  - In `modules/monmon-rs/src/savings_plan.rs`:
    - `test_savings_plan_paused_in_living_off_savings`: given a `SavingsPlanDto` with `savings_percentage = 25`, `items` allocating `£700.00`, calling `apply_living_off_savings_to_savings_plan_dto(&mut dto, 800.00)` sets `living_off_savings_active = true`, `savings_percentage = 0`, `target_amount = 0.0`, `unallocated_amount = 0.0`, `max_surplus = 800.0`, `dto.breadline_month() == 800.0`, `!dto.is_overallocated()`, `!dto.is_percentage_over_max()`, while keeping `dto.items` intact for reference.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cd modules/monmon-rs && cargo test test_savings_plan_paused_in_living_off_savings`
  Expected: FAIL (`apply_living_off_savings_to_savings_plan_dto` not defined).

- [ ] **Step 3: Wire `resolve_effective_income_context` into `spog.rs`, `management.rs`, and `savings_plan.rs` + update templates**
  - **`spog.rs` & `spog.html`:**
    - In `calculate_spog_as_of`, call `crate::savings_only::resolve_effective_income_context(pool, &user_id, as_of).await`.
    - When `ctx.is_living_off_savings`: use `ctx.incoming_total`, `ctx.nominal_payday`, set `savings_plan_cost = Pence::ZERO`, `savings_plan_items = vec![]`, `living_off_savings_active = true`. For the Mini Spending Plan card, if `ctx.settings.plan_key != "active_pot"`, build `SpogSpendingPlanDto` sections dynamically from `ctx.selected_plan` (non-destructive — `pot` table is never mutated).
    - When `!ctx.is_living_off_savings`: behavior is 100% identical to today (`living_off_savings_active = false`).
    - In `spog.html`, when `metrics.living_off_savings_active` is true, label the income figure as `Savings Drawdown` (with tooltip) and note Savings Plan transfers are paused; when false, render exact existing markup.
  - **`management.rs` & `incomings.html`:**
    - In `get_incomings_page` and `get_edit_incoming_page`, call `resolve_effective_income_context(pool, &user_id, as_of)`. When `is_living_off_savings`, pass `Some(LivingOffSavingsIncomingBannerDto { monthly_drawdown, spending_plan_total, outgoings_total, yearly_bills_reserve, nominal_payday, anchored_payday_label, plan_name })` to `IncomingsTemplate`.
    - In `incomings.html`, when `living_off_savings_banner.is_some()`, show the active Savings Drawdown card above the table and display each real incoming row/card muted with a `Paused` badge; when `None`, render exact existing markup.
  - **`savings_plan.rs` & `savings_plan.html`:**
    - In `get_or_create_active_plan_for_date`, check `resolve_effective_income_context(pool, &resolved, None)` (when `as_of_date` is today — or always pass `None` since `/savingsPlan` is live). When `ctx.is_living_off_savings`, use `ctx.incoming_total`, `ctx.nominal_payday`, and call `apply_living_off_savings_to_savings_plan_dto(&mut dto, ctx.spending_plan_total.to_pounds_f32())`.
    - In `savings_plan.html`, when `plan.living_off_savings_active`, render a clear paused banner above the plan explaining that Savings Plan allocations are paused (£0 deducted) while Living off Savings is active and all saved items are preserved untouched.

- [ ] **Step 4: Run all Rust tests to verify they pass**
  Run: `cd modules/monmon-rs && cargo test`
  Expected: PASS (note: update any struct literal test fixtures for `SpogMetrics` and `SavingsPlanDto` in `pot.rs`, `ed.rs`, `savings_plan.rs` to include `living_off_savings_active: false`).

- [ ] **Step 5: Commit**
  ```bash
  git add modules/monmon-rs/src/spog.rs modules/monmon-rs/templates/spog.html modules/monmon-rs/src/management.rs modules/monmon-rs/templates/incomings.html modules/monmon-rs/src/savings_plan.rs modules/monmon-rs/templates/savings_plan.html modules/monmon-rs/src/pot.rs modules/monmon-rs/src/ed.rs
  git commit -m "[agy] Wire Living off Savings mode into SPOG, Incomings, and Savings Plan"
  ```

---

### Task 6: Wire Living Off Savings into Transfer Window, Payday-Anchored Views, Historic Spent, & Ed

**Files:**
- Modify: `modules/monmon-rs/src/transfers.rs:580-660,1015-1280,1535-1660`
- Modify: `modules/monmon-rs/templates/transfers.html` (source badge when `living_off_savings_active`)
- Modify: `modules/monmon-rs/src/management.rs:590-610,775-795,1610-1635`
- Modify: `modules/monmon-rs/src/dig.rs:300-325`
- Modify: `modules/monmon-rs/src/landing.rs:135-155`
- Modify: `modules/monmon-rs/src/historic_spent.rs:1720-1895`
- Modify: `modules/monmon-rs/src/ed.rs:455-540,720-750`

**Interfaces:**
- Consumes (from Task 1): `resolve_effective_income_context`, `resolve_effective_nominal_payday`, `load_savings_only_accounts`
- Produces:
  - Pure helper `pub fn select_living_off_savings_source(included_accounts: &[SavingsOnlyAccountDto]) -> (Option<i64>, String, f32)` in `transfers.rs`
  - `PaydayWindowDto.living_off_savings_active: bool` (serde default `false`)

- [ ] **Step 1: Write failing unit tests in `transfers.rs` and `ed.rs`** *(pins Review Focus #3 & #4)*
  - In `modules/monmon-rs/src/transfers.rs`:
    - `test_select_living_off_savings_source_picks_highest_non_earmarked`: given two included `SHORT_TERM_SAVINGS` accounts (`£2000`, `£7500`), picks the `£7500` one.
    - `test_select_living_off_savings_source_empty_falls_back`: given empty included list (e.g. all accounts earmarked or none exist), returns `(None, "Short-Term Savings Pot", 0.0)`.
    - `test_living_off_savings_waterfall_honest_shortfall_no_double_count`: with real salary `monthly_income = 0.0`, source `SHORT_TERM_SAVINGS` balance `£1000.00`, secondary `SHORT_TERM_SAVINGS` balance `£500.00`, `total_commitments = £2000.00` → `income_alone_covers == false`, waterfall draws from secondary `SHORT_TERM_SAVINGS` without double-counting the source account, and reports remaining shortfall of `£500.00`.
  - In `modules/monmon-rs/src/ed.rs`:
    - `test_ed_prompt_includes_living_off_savings_context_when_active` and omits it when inactive.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cd modules/monmon-rs && cargo test test_select_living_off_savings_source`
  Expected: FAIL (`select_living_off_savings_source` not defined).

- [ ] **Step 3: Implement wiring across `transfers.rs`, `management.rs`, `dig.rs`, `landing.rs`, `historic_spent.rs`, and `ed.rs`**
  - **`transfers.rs` & `transfers.html`:**
    - Resolve `nominal_payday` via `resolve_effective_nominal_payday` in both `get_transfers_page` and `get_transfers_api`.
    - In `calculate_payday_window`, load `EffectiveIncomeContext`. When `ctx.is_living_off_savings`:
      - Select primary source account via `select_living_off_savings_source(&included_sts_accounts)` (never selecting earmarked `yearly_bills_account_id` or active pot accounts!).
      - Skip `SAVINGS_PLAN` allocation items (keep Outgoings Cover, Monthly Pot, and Yearly Bills Reserve transfers).
      - When `ctx.settings.plan_key != "active_pot"`, derive Monthly Pot transfer items from `ctx.selected_plan` sections so Transfers stays aligned with SPOG.
      - Set `monthly_income = 0.0` (so `income_alone_covers` is not falsely `true` and savings are never double-counted); exclude the chosen source account and any earmarked accounts from the Tier 2 liquidity pool so coverage/waterfall draws honestly from remaining non-earmarked `SHORT_TERM_SAVINGS`, then debit, then credit headroom, surfacing genuine shortfall alerts when short-term savings are insufficient.
      - Set `living_off_savings_active = true` on `PaydayWindowDto` and show a concise `"Living off Savings Drawdown"` badge in `transfers.html` when true.
  - **`management.rs` (`get_outgoings_page`, `get_edit_outgoing_page`, `compute_paydays_json`), `dig.rs`, `landing.rs` (`api_payday_disco`):**
    - Replace raw `SELECT incomingmonthday FROM incoming ...` queries with `crate::savings_only::resolve_effective_nominal_payday(&state.pool, &user_id, as_of).await`.
  - **`historic_spent.rs`:**
    - Resolve `nominal_payday` via `resolve_effective_nominal_payday` for cycle slicing.
    - When `is_current` AND `ctx.is_living_off_savings`: override `monthly_income = ctx.incoming_total.to_pounds_f32()` and `cycle_allowance = ctx.spending_plan_total.to_pounds_f32()` for the current in-progress cycle only. Leave all completed historical cycles (`!is_current`) completely unchanged.
  - **`ed.rs`:**
    - Append a `Living off Savings Mode:` section to Ed's SPOG/outgoings prompt context when `ctx.is_living_off_savings` is true, reporting pot balance, monthly burn, and remaining months & days.

- [ ] **Step 4: Run all Rust tests to verify they pass**
  Run: `cd modules/monmon-rs && cargo test`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add modules/monmon-rs/src/transfers.rs modules/monmon-rs/templates/transfers.html modules/monmon-rs/src/management.rs modules/monmon-rs/src/dig.rs modules/monmon-rs/src/landing.rs modules/monmon-rs/src/historic_spent.rs modules/monmon-rs/src/ed.rs
  git commit -m "[agy] Wire Living off Savings mode into Transfers, payday anchoring, Historic Spent, and Ed"
  ```

---

### Task 7: Contract Tests, Playwright E2E Tests (Desktop + Mobile), & Full Verification

**Files:**
- Create: `modules/tests-contract/savings-only.contract.test.mjs`
- Create: `modules/tests-e2e/specs/savings-only.spec.js`

**Interfaces:**
- Consumes: Running `monmon-rs` + local PostgreSQL (`./db/start_local_db.sh`), demo user (`demo`/`demo`)
- Produces: End-to-end automated regression coverage verifying every spec requirement and deactivation round-trip.

- [ ] **Step 1: Write HTTP contract test `modules/tests-contract/savings-only.contract.test.mjs`**
  Cover against real PostgreSQL + `monmon-rs`:
  1. `GET /savingsOnly` returns 200 HTML containing `'Savings Only'`, `Emergency Savings Pot` (`SHORT_TERM_SAVINGS`), and excludes `Vanguard S&S ISA` (`LONG_TERM_SAVINGS`).
  2. `GET /api/savingsOnly` returns JSON where `potPence` strictly equals sum of non-earmarked `SHORT_TERM_SAVINGS` accounts and `spendingPlanOptions` includes `gruelling`.
  3. `GET /api/savingsOnly/status` initially returns `enabled: false`.
  4. `POST /settings/livingOffSavings` with `living_off_savings=on`, `living_off_savings_payday=10`, `living_off_savings_plan_key=gruelling` redirects to `/settings#living-off-savings-card`.
  5. After activation:
     - `GET /api/savingsOnly/status` returns `enabled: true`, `payday: 10`, `spendingPlanName: "Gruelling"`.
     - `GET /api/spog/metrics` returns `livingOffSavingsActive: true`, `savingsPlanTotal: 0`, `surplus` == `216.67`, `incomingTotal == surplus + outgoingTotal + yearlyBillsReserve`, `nextPayDay == 10`.
     - `GET /myIncomings` still lists `Senior Software Engineer Salary` with a `Paused` badge (non-destructive).
     - `GET /api/savings-plan` returns `livingOffSavingsActive: true`, `savingsPercentage: 0`, `targetAmount: 0`.
  6. Deactivating via `POST /settings/livingOffSavings` (unchecked) restores `enabled: false`, restores original SPOG `incomingTotal` & `nextPayDay` (`25`), and removes paused state from `/myIncomings`.

- [ ] **Step 2: Write Playwright E2E test `modules/tests-e2e/specs/savings-only.spec.js`**
  Run across both Desktop and Mobile Chromium projects:
  1. Sign in as `demo`/`demo`, navigate to `/savingsOnly` via nav drawer (**Plans → Savings Only**).
  2. Verify headline runway card, pot total, and contributing `SHORT_TERM_SAVINGS` account; switch `#savings-only-plan-select` to `Gruelling` and assert `#runway-months-days` and `#burn-monthly-total` recalculate live without reload.
  3. Navigate to `/settings`, enable **Living off savings** mode (payday `10`, plan `Gruelling`), submit, and verify `#monmon-living-off-savings-banner` appears with `LIVING OFF SAVINGS` and months/days remaining AND `body` has class `living-off-savings-mode`.
  4. Navigate to `/spog`, `/myIncomings`, and `/transfers`; confirm banner persists on every page, `/myIncomings` shows existing incomings as `Paused`, and `/spog` shows `Savings Drawdown`.
  5. Return to `/settings`, disable **Living off savings** mode, submit, and confirm `#monmon-living-off-savings-banner` is hidden, `body.living-off-savings-mode` is absent, and `/spog` returns to normal salaried figures (`£4,000.00` total income on Day 25).

- [ ] **Step 3: Sync static assets and run ALL verification suites**
  1. Sync & diff `public/` vs `modules/monmon-rs/public/`:
     `cp -ru public/* modules/monmon-rs/public/`
  2. Rust unit tests: `cd modules/monmon-rs && cargo test`
  3. All JS unit tests: `node --test modules/tests-contract/*.unit.test.mjs`
  4. Start local Postgres (`./db/start_local_db.sh`) and local `monmon-rs`, then run:
     - `BASE_URL=http://127.0.0.1:9000 node --test modules/tests-contract/savings-only.contract.test.mjs`
     - `BASE_URL=http://localhost:9000 ./modules/tests-e2e/run.sh specs/savings-only.spec.js`
  5. Verify clean restoration of demo user state after tests and check existing contract/E2E suites for zero regressions.

- [ ] **Step 4: Commit**
  ```bash
  git add modules/tests-contract/savings-only.contract.test.mjs modules/tests-e2e/specs/savings-only.spec.js
  git commit -m "[agy] Add contract and Playwright E2E tests for Savings Only & Living Off Savings mode"
  ```
