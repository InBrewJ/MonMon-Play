# Savings Only & Living Off Savings Mode — Design

**Date:** 2026-12-02
**Status:** Ready for Approval

## Intent & Why

The user is preparing for and entering a period of living off liquid savings rather than regular salary income. MonMon currently assumes active `incoming` records (such as a monthly salary) drive monthly allowances, paydays, transfers, and spending pace.

This feature provides two connected capabilities without disturbing the user's normal salaried setup:
1. **A Savings-Only runway page (`/savingsOnly`)** to model how long liquid short-term savings will last under different Spending Plans alongside recurring outgoings and the Yearly Bills Reserve.
2. **A top-level "Living off savings" mode in `/settings`** that non-destructively pauses current incomings, synthesises monthly income equal to `spending plan + recurring outgoings + Yearly Bills Reserve` on a chosen calendar day (anchored to a working day), and displays a persistent onscreen reminder of remaining months and days until deactivated.

When deactivated, MonMon returns immediately to the exact figures, look, and feel that exist today.

## Goals

### 1. Savings-Only Runway Page (`/savingsOnly`)
- **'Savings only income' pot:**
  - Sums latest balances strictly from non-archived accounts where `UPPER(type) = 'SHORT_TERM_SAVINGS'` (computed via PostgreSQL `LATERAL` latest-balance query), **automatically excluding earmarked accounts**:
    - The user's assigned Yearly Bills Reserve account (`user_access.yearly_bills_account_id`), if it is `SHORT_TERM_SAVINGS`.
    - Any account currently included in the user's active Monthly Pot (`pot_accounts` for the active `MONTHLY` pot), if it is `SHORT_TERM_SAVINGS`.
  - Strictly excludes `LONG_TERM_SAVINGS` (requires transferring to become liquid), `PENSION`, `INVESTMENT`, `DEBIT_SHARED_BILLS`, `CURRENT`/`DEBIT`, `CREDIT`, `LOAN`, `MORTGAGE`, and legacy `'SAVINGS'`.
  - Floors total pot at `£0.00` for runway math. Displays each contributing `SHORT_TERM_SAVINGS` account with its latest balance and freshness, plus any auto-excluded earmarked `SHORT_TERM_SAVINGS` accounts labelled clearly as *"Excluded — earmarked (Yearly Bills Reserve / Monthly Pot)"*.
- **Selectable Spending Plan:**
  - Allows selecting between:
    1. **Active Monthly Pot Spending Plan** (default when present; uses its planned category sections total).
    2. **Saved Spending Plan Presets** from `custom_spending_plan` (each non-archived preset with its name and sections total).
    3. **Built-in `Gruelling` preset** (`£216.67/mo`).
  - Switching plans updates monthly burn, months/days remaining, and estimated run-out date immediately client-side (plain JS using integer pence) with zero server round-trip latency; supports `?plan=<key>` query param for SSR initial selection.
- **Monthly Burn & Runway Calculation:**
  - `monthly_burn = selected_spending_plan + recurring_monthly_outgoings + yearly_bills_reserve`
    - `recurring_monthly_outgoings`: active non-paused, non-archived, non-hidden monthly outgoings (`total_monthly_recurring_outgoings`).
    - `yearly_bills_reserve`: calculated via `load_user_yearly_bills_reserve` using the effective nominal payday.
  - **Months & days remaining** (deterministic calendar-stepped formula from `today`, in integer pence):
    - If `monthly_burn <= 0`: display `—` / `"No monthly outgoings or spending plan configured"`.
    - If `pot <= 0`: display `0 months, 0 days` (`"Pot depleted"`).
    - Otherwise:
      - `full_months = pot_pence / burn_pence` (integer division)
      - `rem_pence = pot_pence % burn_pence`
      - `anchor_date = add_months_clamped(today, full_months)`
      - `next_month_date = add_months_clamped(today, full_months + 1)`
      - `days_in_partial_month = (next_month_date - anchor_date).num_days()`
      - `rem_days = floor((rem_pence * days_in_partial_month) / burn_pence)`
      - `estimated_runout_date = anchor_date + rem_days`
      - Also compute decimal months (`pot_pence as f64 / burn_pence as f64`, formatted to 1 d.p., e.g. `8.5 months`) for quick scanning.
- **Page Hierarchy & Mobile UX (per `AGENTS.md`):**
  - **"At a Glance" upfront hierarchy:** Headline runway (months & days remaining + estimated run-out date) and 'savings only income' pot come first, followed by the Spending Plan selector & monthly burn breakdown, then the contributing (and earmarked-excluded) `SHORT_TERM_SAVINGS` accounts table and excluded-types note, plus a status card linking to `/settings#living-off-savings`.
  - **Mobile `spog-deck` swipe-able cards** with dot headings for the top summary cards on mobile viewports.
  - **Stacked Action Card** layout for the contributing accounts list on mobile viewports.
- **Navigation:**
  - Add **Savings Only** (`/savingsOnly`) to the navigation drawer (`nav_header.html`, under the **Plans** group alongside Savings Plan and Spending Plan), the breadcrumb map, and the global loading overlay labels.

### 2. Top-Level "Living off savings" Setting (`/settings`)
- Stored per user on `user_access` via startup `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` in `db.rs` and updated in `db/schema.sql`:
  - `living_off_savings BOOLEAN NOT NULL DEFAULT FALSE`
  - `living_off_savings_payday INTEGER NOT NULL DEFAULT 1` (valid range `1..=31`, clamped on write/read)
  - `living_off_savings_plan_key VARCHAR(64) NOT NULL DEFAULT 'active_pot'` (values: `'active_pot'`, `'gruelling'`, or `'custom:<id>'`)
- New dedicated **Living off Savings Mode** card on `/settings` (`#living-off-savings-card`):
  - Toggle switch/checkbox to activate or deactivate **Living off savings** mode.
  - **Payday (Calendar Day of Month, 1–31):** Input defaulting to `1` (or pre-filled from user's current payday if never configured). Uses MonMon's existing payday anchoring (`get_actual_payday_date` — clamps to month length and shifts weekends/bank holidays back to the preceding working day). Shows a live preview of the next anchored payday date.
  - **Spending Plan:** Dropdown listing `Active Monthly Pot (<name> — £X.XX/mo)`, each saved custom preset (`<name> — £X.XX/mo`), and `Gruelling (£216.67/mo)`.
  - **Non-destructive preset resolution *(Agent call)*:** Saving Settings with a preset (`custom:<id>` or `gruelling`) does **not** archive or overwrite the user's `pot` table row. Instead, SPOG and Transfers dynamically resolve the selected Spending Plan's name, sections, and total from `living_off_savings_plan_key` while Living off Savings is active (and when `'active_pot'` is selected, they follow `/myMonthlyPot` dynamically). When Living off Savings is deactivated, the user's original Monthly Pot is 100% untouched with zero DB churn or pot-interval gaps in `/historicSpent`.
  - Dedicated form endpoint `POST /settings/livingOffSavings` (so toggling Living off Savings doesn't collide with regional/birthday settings; clears `ed::clear_ed_cache(&user_id)` and redirects back to `/settings`).

### 3. System-Wide Behavior When "Living off savings" Is Active
- **Non-destructive incoming pause:** Real `incoming` rows remain completely untouched in PostgreSQL.
- **Centralised resolver (`src/savings_only.rs`):**
  - `resolve_effective_income_context(pool, user_id, as_of)`:
    - When `as_of.is_some()` (Time Travel historical view) **or** `living_off_savings == false`: returns normal DB `incomings`, normal DB `nominal_payday`, `is_living_off_savings = false`, `savings_plan_paused = false`.
    - When `as_of.is_none()` **and** `living_off_savings == true`:
      - `nominal_payday = living_off_savings_payday.clamp(1, 31)`
      - Computes `recurring_outgoings` and `yearly_bills_reserve` against `nominal_payday`
      - Resolves `selected_spending_plan` (name, sections, and `spending_plan_total`) from `living_off_savings_plan_key` (falling back gracefully to active pot, or `£0.00` if deleted/missing)
      - `incoming_total = spending_plan_total + recurring_outgoings + yearly_bills_reserve`
      - `is_living_off_savings = true`, `savings_plan_paused = true`
      - Also returns `short_term_savings_pot` (excluding earmarked accounts) and `runway` (`full_months`, `rem_days`, `decimal_months`, `estimated_runout_date`).
- **Consumer updates:**
  - **SPOG (`/spog`, `/api/spog`):** Uses resolver's `incoming_total`, `nominal_payday`, and (when `living_off_savings_plan_key != 'active_pot'`) the selected preset's spending plan sections/name for the Mini Spending Plan card. When `savings_plan_paused`, `savings_plan_cost = Pence::ZERO` and `savings_plan_items = vec![]`, so `surplus = spending_plan_total` and `max_per_day`, `max_per_week`, `max_per_month` align 1:1 with the Spending Plan. Payday transfer count/total includes Yearly Bills Reserve only (not paused Savings Plan items).
  - **Incomings (`/myIncomings`):** Keeps loading real DB `incoming` rows so nothing is lost. When Living off Savings is active, renders a prominent status card at the top showing the active synthesised monthly drawdown (`£X.XX` on Day `D`, anchored working day, with link to `/savingsOnly` and `/settings`) and visually marks all existing real incoming rows/cards as **Paused** (muted styling + `Paused` badge, still editable/deletable).
  - **Transfer Window (`/transfers`, `/api/transfers`) *(Agent call on coverage & waterfall)*:**
    - Uses resolver's `nominal_payday` and selected Spending Plan sections.
    - Pauses `SAVINGS_PLAN` allocation transfer items (keeps Outgoings Cover, Monthly Pot, and Yearly Bills Reserve transfers).
    - Uses the highest-balance non-earmarked `SHORT_TERM_SAVINGS` account as the primary source account (falling back to `"Short-Term Savings Pot"` with `£0.00` balance if none exists), so bills, Monthly Pot, and Yearly Bills Reserve appear as explicit drawdown transfers out of short-term savings.
    - **Honest coverage & waterfall:** Treats real salary `monthly_income` as `£0.00` (never faking `income_alone_covers = true` or double-counting savings). Evaluates coverage against the source `SHORT_TERM_SAVINGS` account balance first, then runs the liquidity waterfall across any remaining non-earmarked `SHORT_TERM_SAVINGS` accounts, then secondary debit, then credit headroom — surfacing genuine shortfall alerts when short-term savings cannot cover the month's commitments.
  - **Savings Plan (`/savingsPlan`, `/api/savingsPlan`) *(Agent call on paused semantics)*:**
    - Sets `savings_plan_paused = true`, effective `savings_percentage = 0`, `target_amount = 0.0`, `unallocated_amount = 0.0`, and `breadline_month() = spending_plan_total` (suppressing false `is_overallocated` / `is_percentage_over_max` warnings and keeping `transfers.rs`'s `max_pot_allowance` aligned).
    - Preserves the user's saved `savings_plan` and `savings_plan_item` rows completely untouched in DB, displaying a clear banner on `/savingsPlan` that allocations are paused while Living off Savings is active and will resume automatically upon deactivation.
  - **Outgoings (`/myOutgoings`), Balances (`/myBalances`), Spending Pace (`/spendingPace`), Monzo Dig (`/dig`), Payday Disco (`/api/paydayDisco`):** All use the resolver's `nominal_payday` (and `management::compute_paydays_json` uses it too) so pay cycles, "today" lines, and payday celebrations align with the chosen savings payday.
  - **Historic Spent (`/historicSpent`):** Kept simple (confirmed by user) — uses the effective `nominal_payday` for cycle slicing, applies the Living off Savings allowance only to the current in-progress cycle (`is_current`), and leaves all past completed cycles grounded in historical `incoming` records with no period-history table or bridge-cycle stitching.
  - **Ed (`/api/ed/...`):** Includes Living off Savings mode status, non-earmarked `SHORT_TERM_SAVINGS` pot, monthly burn, and remaining months & days in Ed's prompt context so AI guidance reflects runway reality.

### 4. Persistent Onscreen Reminder & Look/Feel
- **Global sticky banner in `nav_header.html` (`#monmon-living-off-savings-banner`):**
  - Rendered on every authenticated page whenever `living_off_savings` is active (hidden during Time Travel since Time Travel views historical dates).
  - Shows:
    - `LIVING OFF SAVINGS` pill badge
    - Prominent live countdown: **`X months, Y days remaining`** (or `"Pot depleted"` / `"No monthly burn"`)
    - Compact figures: `£{pot} pot · £{burn}/mo`
    - Quick links: `Runway` (`/savingsOnly`) and `Settings` (`/settings#living-off-savings`).
  - Adds `living-off-savings-mode` class to `document.body` while active for a subtle, cohesive visual cue (readable in both light and dark themes, responsive on mobile).
- **Hydration & freshness:**
  - `GET /api/savingsOnly/status` returns compact JSON (`enabled`, `payday`, `anchoredPaydayDate`, `potPence`, `monthlyBurnPence`, `fullMonths`, `remDays`, `decimalMonths`, `estimatedRunoutDate`, `spendingPlanName`).
  - Plain JS in `public/javascripts/savings-only-banner.js` (included via `nav_scripts.html`, mirrored to `modules/monmon-rs/public/javascripts/`) reads a `sessionStorage` cache (`monmon_los_status_<uid>`) synchronously on load for zero-flicker paint, then refreshes from `/api/savingsOnly/status` so any balance/outgoing/spending-plan change immediately updates the banner.
  - Saving `/settings/livingOffSavings` or logging out clears the `sessionStorage` cache.
- **Clean deactivation:** When `living_off_savings` is set to `false`, the banner is hidden, `body.living-off-savings-mode` is removed, and all figures, look, and feel revert 100% to normal MonMon.

## Non-Goals & Anti-Goals

- Do not include `LONG_TERM_SAVINGS`, `PENSION`, `INVESTMENT`, `DEBIT_SHARED_BILLS`, `CURRENT`/`DEBIT`, `CREDIT`, `LOAN`, `MORTGAGE`, legacy `'SAVINGS'`, or earmarked `SHORT_TERM_SAVINGS` accounts (`yearly_bills_account_id`, active Monthly Pot accounts) in the `'savings only income'` pot.
- Do not modify, pause, or archive real rows in `incoming`, `pot`, or `savings_plan`.
- Do not model investment growth, interest accrual, or inflation in runway projections.
- Do not track historical Living-off-Savings activation periods or rewrite completed historical salary cycles in `/historicSpent` or Time Travel.
- Do not use CoffeeScript or add frontend frameworks.
- Do not run deploy scripts.

## Constraints

- **Stack:** Rust Axum + SQLx (PostgreSQL) + Askama templates (`modules/monmon-rs`), plain JavaScript (`.js`) in `public/javascripts/` mirrored to `modules/monmon-rs/public/javascripts/`.
- **Money precision:** Server-side money math uses `crate::money::Pence` (integer pence); client-side live calculator on `/savingsOnly` uses integer pence.
- **PostgreSQL first (per `AGENTS.md`):** Aggregate latest non-earmarked `SHORT_TERM_SAVINGS` account balances directly in PostgreSQL using `LATERAL` queries.
- **Schema & migrations:** Apply idempotent `ALTER TABLE user_access ADD COLUMN IF NOT EXISTS ...` in `modules/monmon-rs/src/db.rs` and keep `db/schema.sql` updated so fresh local/CI databases include the columns immediately.
- **Offline / PWA awareness:** Ensure `/savingsOnly` is treated as a read-only-safe page offline and `/api/savingsOnly/status` degrades gracefully to cached `sessionStorage` when offline.

## Approaches Considered

1. **Centralised "Living off Savings" Resolver + Lightweight Global Banner *(Chosen)*:**
   - Single `src/savings_only.rs` module computes the non-earmarked `SHORT_TERM_SAVINGS` pot, runway, and `resolve_effective_income_context(...)`; user settings live on `user_access`; ~7 income/payday consumers read from the resolver; `nav_header.html` hydrates the sticky banner via `/api/savingsOnly/status` + `sessionStorage` instant-paint cache.
   - *Trade-off:* Explicit updates to ~7 consumer call sites, with a lightweight background fetch per navigation to keep the banner live.
   - *Why chosen:* Single source of truth, zero stale cached income figures, real `incoming` / `pot` / `savings_plan` records stay completely untouched, avoids bloating all ~18 Askama template structs, and cleanly isolates Time Travel and historical cycles.

2. **Intercept `db::list_incomings_as_of` + SSR Banner in Every Template *(Rejected)*:**
   - Synthesise a fake `Incoming` inside `db::list_incomings_as_of` and thread a banner struct into all ~18 Askama templates.
   - *Why rejected:* Creates a circular dependency (synthetic income requires outgoings + Yearly Bills Reserve which require payday), leaks fake rows into `/myIncomings` and historical consumers, and causes unnecessary template churn.

3. **Pause Real `incoming` Rows + Insert a Stored Synthetic `incoming` Row *(Rejected)*:**
   - Add a `paused` flag to `incoming` and persist a synthetic `"Living off Savings"` incoming row.
   - *Why rejected:* Stored income amount immediately goes stale whenever outgoings, Yearly Bills Reserve, or Spending Plan change; pollutes incoming history, global search, and waste bin.

## Decided Details

- **Pot definition:** Strictly `SHORT_TERM_SAVINGS` accounts only, auto-excluding earmarked `yearly_bills_account_id` and active Monthly Pot accounts (confirmed by user).
- **Plan type:** Selectable **Spending Plans** (Active Monthly Pot, saved custom presets, built-in Gruelling), with Savings Plan deductions effectively paused at `£0` while Living off Savings is active (confirmed by user).
- **Payday schedule:** Calendar day of month (`1..=31`), anchored back to a working day using MonMon's existing `get_actual_payday_date` (confirmed by user).
- **Non-destructive pause & preset resolution:** Existing `incoming`, `pot`, and `savings_plan` rows remain untouched in DB and return immediately upon deactivation (confirmed by user; non-destructive preset resolution without mutating `pot` is an agent call).
- **Historic Spent:** Simple — Living off Savings applies to the current in-progress cycle only; completed historical cycles remain driven by historical `incoming` rows (confirmed by user).

## Left to the Builder

- Exact HTML/CSS styling, icons, colour palette for the `living-off-savings-mode` banner (consistent with existing `nav_header.html` banners and light/dark CSS variables), and responsive layout details for `savings_only.html`.
- Exact route names for JSON helpers (e.g. `GET /savingsOnly`, `GET /api/savingsOnly`, `GET /api/savingsOnly/status`, `POST /settings/livingOffSavings`).
- Exact breakdown of Rust unit tests (runway edge cases, earmarked pot filtering, resolver on/off/time-travel, Transfer Window coverage/waterfall in Living off Savings mode, Savings Plan paused state), Node JS unit tests for the live runway calculator and banner hydration, contract tests, and Playwright E2E tests (desktop + mobile).
