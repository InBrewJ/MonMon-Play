use crate::spog::resolve_user_id;
use askama::Template;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, Json, Redirect, Response},
    Form,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::sync::Arc;
use crate::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsPlanItemDto {
    pub id: i64,
    pub savings_plan_id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub item_type: String,
    pub account_id: Option<i64>,
    pub account_name: Option<String>,
    pub account_type: Option<String>,
    pub account_limit: Option<f32>,
    pub current_balance: Option<f32>,
    pub debt_owed: f32,
    pub remaining_to_target: f32,
    pub rough_months: Option<i32>,
    pub target_amount: f32,
    pub monthly_amount: f32,
    pub priority: i32,
    pub locked: bool,
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsPlanSummaryDto {
    pub id: i64,
    pub name: String,
    pub savings_percentage: i32,
    pub created_at: i64,
    pub items_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsPlanDto {
    pub id: i64,
    pub user_id: String,
    pub name: String,
    pub savings_percentage: i32,
    pub incoming_total: f32,
    pub outgoing_total: f32,
    pub yearly_bills_reserve: f32,
    pub yearly_bills_reserve_account: Option<String>,
    pub yearly_bills_reserve_tooltip: Option<String>,
    pub yearly_bills_count: usize,
    pub cycle_yearly_bills_coverage: crate::models::CycleYearlyBillsCoverage,
    #[serde(default)]
    pub is_payday_today: bool,
    #[serde(default)]
    pub planning_for_next_payday: bool,
    #[serde(default)]
    pub today_payday_label: String,
    #[serde(default)]
    pub next_payday_label: String,
    pub target_amount: f32,
    pub total_allocated: f32,
    pub unallocated_amount: f32,
    pub max_surplus: f32,
    pub items: Vec<SavingsPlanItemDto>,
    pub previous_plans: Vec<SavingsPlanSummaryDto>,
    #[serde(default)]
    pub living_off_savings_active: bool,
}

/// Pauses monthly Savings Plan percentage/target allocations when Living off Savings mode
/// is active while preserving all saved items intact for reference.
pub fn apply_living_off_savings_to_savings_plan_dto(
    dto: &mut SavingsPlanDto,
    spending_plan_total: f32,
) {
    dto.living_off_savings_active = true;
    dto.savings_percentage = 0;
    dto.target_amount = 0.0;
    dto.unallocated_amount = 0.0;
    dto.max_surplus = (spending_plan_total.max(0.0) * 100.0).round() / 100.0;
}

pub fn compute_max_surplus_after_reserve(
    incoming_total: f32,
    outgoing_total: f32,
    yearly_bills_reserve: f32,
) -> f32 {
    let raw = (incoming_total - outgoing_total - yearly_bills_reserve.max(0.0)).max(0.0);
    (raw * 100.0).round() / 100.0
}

/// Resolves the effective planning date for `/savingsPlan` on payday so users who finish
/// today's payday transfers can immediately toggle into "Next Payday" planning mode
/// without Yearly Bills Reserve under-counting today as an unspent funding payday.
pub fn resolve_savings_plan_target_date(
    today: chrono::NaiveDate,
    nominal_payday: i32,
    plan_for: Option<&str>,
) -> (chrono::NaiveDate, bool, bool, String, String) {
    let nominal = nominal_payday.max(1);
    let cycle_start = crate::anchoring::find_last_payday_date(today, nominal);
    let cycle_end = crate::anchoring::find_next_payday_date(today, nominal);
    let is_payday_today = today == cycle_start;
    let planning_for_next = is_payday_today && plan_for == Some("next");
    let effective_date = if planning_for_next { cycle_end } else { today };
    let today_label = cycle_start.format("%d %b").to_string();
    let next_label = cycle_end.format("%d %b").to_string();
    (
        effective_date,
        is_payday_today,
        planning_for_next,
        today_label,
        next_label,
    )
}

impl SavingsPlanDto {
    pub fn has_yearly_bills_reserve(&self) -> bool {
        self.yearly_bills_reserve >= 0.005
    }
    pub fn is_percentage_over_max(&self) -> bool {
        self.savings_percentage > self.max_percent()
    }
    pub fn is_overallocated(&self) -> bool {
        self.unallocated_amount < 0.0
    }
    pub fn breadline_month(&self) -> f32 {
        (((self.max_surplus - self.target_amount).max(0.0)) * 100.0).round() / 100.0
    }
    pub fn breadline_week(&self) -> f32 {
        (((self.max_surplus - self.target_amount).max(0.0) / 4.33) * 100.0).round() / 100.0
    }
    pub fn breadline_day(&self) -> f32 {
        (((self.max_surplus - self.target_amount).max(0.0) / 30.0) * 100.0).round() / 100.0
    }
    pub fn abs_unallocated(&self) -> f32 {
        self.unallocated_amount.abs()
    }
    pub fn max_percent(&self) -> i32 {
        if self.incoming_total > 0.0 {
            100.min(0.max(((self.max_surplus / self.incoming_total) * 100.0).floor() as i32))
        } else {
            100
        }
    }
    pub fn snap_percent_for_budget(&self, budget: f32) -> i32 {
        if self.incoming_total <= 0.0 {
            return 0;
        }
        let target_pot = (self.max_surplus - budget).max(0.0);
        let pct = ((target_pot / self.incoming_total) * 100.0).floor() as i32;
        0.max(self.max_percent().min(pct))
    }
}

impl SavingsPlanItemDto {
    pub fn is_debt_paid_off(&self) -> bool {
        self.debt_owed <= 0.0
    }
    pub fn is_target_reached(&self) -> bool {
        self.target_amount > 0.0 && self.remaining_to_target <= 0.0
    }
    pub fn has_target(&self) -> bool {
        self.target_amount > 0.0
    }
    pub fn has_limit(&self) -> bool {
        self.account_limit.map(|l| l > 0.0).unwrap_or(false)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsPlanQuery {
    #[serde(alias = "user_id")]
    pub user_id: Option<String>,
    #[serde(rename = "for")]
    pub plan_for: Option<String>,
}

impl SavingsPlanQuery {
    pub fn get_user_id(&self) -> String {
        self.user_id
            .clone()
            .unwrap_or_else(|| "demo".to_string())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateItemPayload {
    pub name: String,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    #[serde(alias = "target_amount")]
    pub target_amount: Option<f32>,
    #[serde(alias = "monthly_amount")]
    pub monthly_amount: Option<f32>,
    pub priority: Option<i32>,
    #[serde(alias = "account_id")]
    pub account_id: Option<i64>,
    #[serde(alias = "user_id")]
    pub user_id: Option<String>,
    #[serde(alias = "plan_id")]
    pub plan_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyPotInfoDto {
    pub id: i64,
    pub name: Option<String>,
    pub budget: f32,
    pub pot_total_balance: f32,
    pub accounts_count: usize,
}

impl MonthlyPotInfoDto {
    pub fn has_budget(&self) -> bool {
        self.budget > 0.005
    }
    pub fn target_budget(&self) -> f32 {
        if self.has_budget() {
            self.budget
        } else {
            self.pot_total_balance
        }
    }
}

#[derive(Template)]
#[template(path = "savings_plan.html")]
pub struct SavingsPlanTemplate {
    pub plan: SavingsPlanDto,
    pub accounts: Vec<AccountSimple>,
    pub editing: bool,
    pub editing_item: Option<SavingsPlanItemDto>,
    pub monthly_pot: Option<MonthlyPotInfoDto>,
}

impl SavingsPlanTemplate {
    pub fn is_selected_account(&self, acc_id: &i64) -> bool {
        if let Some(ref item) = self.editing_item {
            item.account_id == Some(*acc_id)
        } else {
            false
        }
    }

    pub fn pot_target_budget(&self) -> f32 {
        self.monthly_pot.as_ref().map(|p| p.target_budget()).unwrap_or(0.0)
    }

    pub fn pot_snap_percent(&self) -> i32 {
        if let Some(ref pot) = self.monthly_pot {
            self.plan.snap_percent_for_budget(pot.target_budget())
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSimple {
    pub id: i64,
    pub name: String,
    pub account_type: String,
    pub balance: f32,
    pub limit: f32,
}

// -------------------------------------------------------------
// Pure Domain Calculations (Mirrored from SavingsPlanTest.java)
// -------------------------------------------------------------

pub fn calculate_debt_owed(
    account_type: Option<&str>,
    limit: Option<f32>,
    current_balance: Option<f32>,
    target_amount: f32,
) -> f32 {
    let lim = limit.unwrap_or(0.0);
    let bal = current_balance.unwrap_or(0.0);

    match account_type.map(|s| s.to_uppercase()).as_deref() {
        Some("CREDIT") => (lim - bal).max(0.0),
        Some("DEBIT") | Some("DEBIT_SHARED_BILLS") => {
            if bal < 0.0 {
                (-bal).max(0.0)
            } else {
                0.0
            }
        }
        Some("LOAN") => bal.max(0.0),
        _ => {
            if target_amount > 0.0 {
                target_amount
            } else {
                (lim - bal).max(0.0)
            }
        }
    }
}

pub fn calculate_remaining_to_target(
    current_balance: Option<f32>,
    target_amount: f32,
) -> f32 {
    let bal = current_balance.unwrap_or(0.0);
    (target_amount - bal).max(0.0)
}

pub fn calculate_rough_months_to_payoff(debt_owed: f32, monthly_amount: f32) -> Option<i32> {
    if debt_owed <= 0.0 {
        Some(0)
    } else if monthly_amount <= 0.0 {
        None
    } else {
        Some((debt_owed / monthly_amount).ceil() as i32)
    }
}

pub fn calculate_rough_months_to_target(
    remaining_to_target: f32,
    monthly_amount: f32,
    target_amount: f32,
) -> Option<i32> {
    if target_amount <= 0.0 {
        None
    } else if remaining_to_target <= 0.0 {
        Some(0)
    } else if monthly_amount <= 0.0 {
        None
    } else {
        Some((remaining_to_target / monthly_amount).ceil() as i32)
    }
}

pub fn scale_items_proportionally(items: &mut [SavingsPlanItemDto], target_pot: f32) {
    if items.is_empty() {
        return;
    }

    let initial_total: f32 = items.iter().filter(|i| !i.locked).map(|i| i.monthly_amount).sum();
    let locked_total: f32 = items.iter().filter(|i| i.locked).map(|i| i.monthly_amount).sum();
    let available_pot = (target_pot - locked_total).max(0.0);

    let unlocked_count = items.iter().filter(|i| !i.locked).count();
    if unlocked_count == 0 {
        return;
    }

    if initial_total <= 0.0 {
        let equal_share = ((available_pot / unlocked_count as f32) * 100.0).round() / 100.0;
        for it in items.iter_mut() {
            if !it.locked {
                it.monthly_amount = equal_share;
            }
        }
    } else {
        let ratio = available_pot / initial_total;
        for it in items.iter_mut() {
            if !it.locked {
                it.monthly_amount = ((it.monthly_amount * ratio) * 100.0).round() / 100.0;
            }
        }
    }
}

pub fn balance_items_evenly(items: &mut [SavingsPlanItemDto], target_pot: f32) {
    let locked_total: f32 = items.iter().filter(|i| i.locked).map(|i| i.monthly_amount).sum();
    let available_pot = (target_pot - locked_total).max(0.0);
    let unlocked_count = items.iter().filter(|i| !i.locked).count();
    if unlocked_count == 0 {
        return;
    }
    let share = ((available_pot / unlocked_count as f32) * 100.0).round() / 100.0;
    for it in items.iter_mut() {
        if !it.locked {
            it.monthly_amount = share;
        }
    }
}

pub fn trim_items_deficit(items: &mut [SavingsPlanItemDto], target_pot: f32) {
    let total_allocated: f32 = items.iter().map(|i| i.monthly_amount).sum();
    if total_allocated <= target_pot {
        return;
    }
    let mut deficit = total_allocated - target_pot;

    // Traverse unlocked items in reverse priority (lowest priority first)
    for it in items.iter_mut().rev() {
        if !it.locked && it.monthly_amount > 0.0 {
            if it.monthly_amount >= deficit {
                it.monthly_amount = ((it.monthly_amount - deficit) * 100.0).round() / 100.0;
                break;
            } else {
                deficit -= it.monthly_amount;
                it.monthly_amount = 0.0;
            }
        }
    }
}

/// A debt-payoff slice proposed by one of the "Add all ..." bulk actions.
#[derive(Debug, Clone, PartialEq)]
pub struct DebtCandidate {
    pub account_id: i64,
    pub name: String,
    pub debt: f32,
}

fn is_debit_type(t: &str) -> bool {
    matches!(t.to_uppercase().as_str(), "DEBIT" | "DEBIT_SHARED_BILLS")
}

/// Mirrors Java `SavingsPlanController.addAllOverdrafts`: overdrawn debit accounts not yet in the
/// plan; if none are overdrawn, falls back to debit accounts with a configured overdraft limit.
pub fn select_overdraft_candidates(
    accounts: &[AccountSimple],
    already_linked: &[i64],
) -> Vec<DebtCandidate> {
    let free = |a: &&AccountSimple| is_debit_type(&a.account_type) && !already_linked.contains(&a.id);
    let mut picked: Vec<&AccountSimple> =
        accounts.iter().filter(free).filter(|a| a.balance < 0.0).collect();
    if picked.is_empty() {
        picked = accounts.iter().filter(free).filter(|a| a.limit > 0.0).collect();
    }
    picked
        .into_iter()
        .map(|a| DebtCandidate {
            account_id: a.id,
            name: format!("{} Overdraft", a.name),
            debt: if a.balance < 0.0 { a.balance.abs() } else { a.limit },
        })
        .collect()
}

/// Mirrors Java `SavingsPlanController.addAllCreditCards`: credit cards with an outstanding
/// balance that are not already in the plan.
pub fn select_credit_card_candidates(
    accounts: &[AccountSimple],
    already_linked: &[i64],
) -> Vec<DebtCandidate> {
    accounts
        .iter()
        .filter(|a| a.account_type.eq_ignore_ascii_case("CREDIT") && !already_linked.contains(&a.id))
        .filter_map(|a| {
            let mut debt = (a.limit - a.balance).max(0.0);
            if debt <= 0.0 && a.limit == 0.0 && a.balance > 0.0 {
                debt = a.balance;
            }
            if debt > 0.0 {
                Some(DebtCandidate { account_id: a.id, name: a.name.clone(), debt })
            } else {
                None
            }
        })
        .collect()
}

/// Extracts `amount_<itemId>=<value>` pairs from the "Save Slices" form (Java `saveAllocations`).
/// Malformed keys/values are ignored and negative amounts are clamped to zero.
pub fn parse_allocation_amounts(
    form: &std::collections::HashMap<String, String>,
) -> Vec<(i64, f32)> {
    let mut out: Vec<(i64, f32)> = form
        .iter()
        .filter_map(|(k, v)| {
            let id = k.strip_prefix("amount_")?.parse::<i64>().ok()?;
            let amt = v.trim().parse::<f32>().ok()?;
            Some((id, amt.max(0.0)))
        })
        .collect();
    out.sort_by_key(|(id, _)| *id);
    out
}

/// Mirrors the Java "Allocate max" button: the whole positive unallocated amount.
#[allow(dead_code)]
pub fn allocate_max_amount(unallocated: f32) -> f32 {
    unallocated.max(0.0)
}

/// Mirrors the Java "Take off deficit" button: reduce the slice by the over-allocation, never below zero.
#[allow(dead_code)]
pub fn deduct_deficit_from_slice(current_slice: f32, unallocated: f32) -> f32 {
    if unallocated >= 0.0 {
        return current_slice;
    }
    ((current_slice + unallocated).max(0.0) * 100.0).round() / 100.0
}

// -------------------------------------------------------------
// Database Helpers & Loaders
// -------------------------------------------------------------

#[allow(dead_code)]
pub async fn get_user_incoming_total(pool: &PgPool, user_id: &str) -> f32 {
    let row = sqlx::query(
        r#"
        SELECT COALESCE(SUM(netvalue), 0.0)::real AS total
        FROM incoming
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        "#,
    )
    .bind(user_id)
    .fetch_one(pool)
    .await;

    match row {
        Ok(r) => r.get::<f32, _>("total"),
        Err(_) => 0.0,
    }
}

#[allow(dead_code)]
pub async fn get_user_nominal_payday(pool: &PgPool, user_id: &str) -> i32 {
    sqlx::query_scalar(
        "SELECT incomingmonthday FROM incoming WHERE (userid = $1 OR user_id = $1) AND (archived IS NULL OR archived = false) AND payday = true ORDER BY id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(25)
    .max(1)
}

pub async fn get_or_create_active_plan(pool: &PgPool, user_id: &str) -> Result<SavingsPlanDto, sqlx::Error> {
    get_or_create_active_plan_for_date(pool, user_id, chrono::Local::now().date_naive(), None).await
}

pub async fn get_or_create_active_plan_for_date(
    pool: &PgPool,
    user_id: &str,
    as_of_date: chrono::NaiveDate,
    plan_for: Option<&str>,
) -> Result<SavingsPlanDto, sqlx::Error> {
    get_or_create_active_plan_for_date_as_of(pool, user_id, as_of_date, plan_for, None).await
}

pub async fn get_or_create_active_plan_for_date_as_of(
    pool: &PgPool,
    user_id: &str,
    as_of_date: chrono::NaiveDate,
    plan_for: Option<&str>,
    time_travel_as_of: Option<chrono::NaiveDate>,
) -> Result<SavingsPlanDto, sqlx::Error> {
    let resolved = resolve_user_id(pool, user_id).await;

    let plan_row = sqlx::query(
        r#"
        SELECT id, name, savingspercentage
        FROM savings_plan
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        ORDER BY createdat DESC NULLS LAST
        LIMIT 1
        "#,
    )
    .bind(&resolved)
    .fetch_optional(pool)
    .await?;

    let (plan_id, name, savings_percentage) = match plan_row {
        Some(row) => (
            row.get::<i64, _>("id"),
            row.get::<String, _>("name"),
            row.get::<i32, _>("savingspercentage"),
        ),
        None => {
            let now = chrono::Utc::now().timestamp_millis();
            let new_row = sqlx::query(
                r#"
                INSERT INTO savings_plan (id, userid, user_id, "userId", name, savingspercentage, archived, createdat, lastupdated, last_updated, created_at, updated_at)
                VALUES (nextval('hibernate_sequence'), $1, $1, $1, 'Monthly Savings Plan', 0, false, $2, $2, $2, $2, $2)
                RETURNING id
                "#,
            )
            .bind(&resolved)
            .bind(now)
            .fetch_one(pool)
            .await?;

            (new_row.get::<i64, _>("id"), "Monthly Savings Plan".to_string(), 0)
        }
    };

    let items_rows = sqlx::query(
        r#"
        SELECT 
            i.id, i.savings_plan_id, i.name, COALESCE(i.type, 'SAVINGS_TARGET') AS item_type,
            i.account_id, COALESCE(i.targetamount, 0.0)::real AS targetamount,
            COALESCE(i.monthlyamount, 0.0)::real AS monthlyamount,
            COALESCE(i.priority, 1) AS priority,
            COALESCE(i.locked, false) AS locked,
            COALESCE(i.archived, false) AS archived,
            a.name AS account_name,
            a.type AS account_type,
            COALESCE(a.account_limit, 0.0)::real AS account_limit,
            COALESCE((SELECT b.value FROM balance b WHERE b.account_id = a.id AND (b.archived IS NULL OR b.archived = false) ORDER BY b.timestamp DESC LIMIT 1), 0.0)::real AS current_balance
        FROM savings_plan_item i
        LEFT JOIN account a ON a.id = i.account_id
        WHERE i.savings_plan_id = $1
          AND (i.archived IS NULL OR i.archived = false)
        ORDER BY i.priority ASC NULLS LAST, i.id ASC
        "#,
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await?;

    let items: Vec<SavingsPlanItemDto> = items_rows
        .into_iter()
        .enumerate()
        .map(|(idx, r)| {
            let account_type: Option<String> = r.get("account_type");
            let account_limit: Option<f32> = Some(r.get("account_limit"));
            let current_balance: Option<f32> = Some(r.get("current_balance"));
            let target_amount: f32 = r.get("targetamount");
            let monthly_amount: f32 = r.get("monthlyamount");
            let item_type: String = r.get("item_type");

            let debt_owed = if item_type == "DEBT_PAYOFF" {
                calculate_debt_owed(account_type.as_deref(), account_limit, current_balance, target_amount)
            } else {
                0.0
            };

            let remaining_to_target = if item_type == "SAVINGS_TARGET" {
                calculate_remaining_to_target(current_balance, target_amount)
            } else {
                0.0
            };

            let rough_months = if item_type == "DEBT_PAYOFF" {
                calculate_rough_months_to_payoff(debt_owed, monthly_amount)
            } else {
                calculate_rough_months_to_target(remaining_to_target, monthly_amount, target_amount)
            };

            SavingsPlanItemDto {
                id: r.get("id"),
                savings_plan_id: r.get("savings_plan_id"),
                name: r.get("name"),
                item_type,
                account_id: r.get("account_id"),
                account_name: r.get("account_name"),
                account_type,
                account_limit,
                current_balance,
                debt_owed,
                remaining_to_target,
                rough_months,
                target_amount,
                monthly_amount,
                priority: (idx + 1) as i32,
                locked: r.get("locked"),
                archived: r.get("archived"),
            }
        })
        .collect();

    // Rebalance priorities in DB
    for item in &items {
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2")
            .bind(item.priority)
            .bind(item.id)
            .execute(pool)
            .await;
    }

    let income_ctx = crate::savings_only::resolve_effective_income_context(
        pool,
        &resolved,
        time_travel_as_of,
    )
    .await?;
    let incoming_total = income_ctx.incoming_total.to_pounds_f32();
    let outgoings = crate::db::list_outgoings_as_of(pool, &resolved, time_travel_as_of)
        .await
        .unwrap_or_default();
    let nominal_payday = income_ctx.nominal_payday.max(1);
    let as_of_epoch_end =
        time_travel_as_of.map(|d| d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp());
    let (
        effective_date,
        is_payday_today,
        planning_for_next_payday,
        today_payday_label,
        next_payday_label,
    ) = resolve_savings_plan_target_date(as_of_date, nominal_payday, plan_for);

    // Monthly income budget deducts recurring monthly outgoings + Yearly Bills Reserve.
    // Cycle-due yearly bills are checked against their outgoing accounts (and alerted if short)
    // rather than automatically deducted from a single month's salary.
    let outgoing_total = crate::models::total_monthly_recurring_outgoings(&outgoings);
    let cycle_yearly_bills_coverage = crate::db::load_cycle_yearly_bills_coverage(
        pool,
        &outgoings,
        effective_date,
        nominal_payday,
        as_of_epoch_end,
    )
    .await;
    let yearly_reserve_info = crate::db::load_user_yearly_bills_reserve(
        pool,
        &resolved,
        effective_date,
        nominal_payday,
        &outgoings,
        as_of_epoch_end,
    )
    .await;
    let (yearly_bills_reserve, yearly_bills_reserve_account, yearly_bills_reserve_tooltip, yearly_bills_count) =
        match yearly_reserve_info {
            Some(info) if info.calc.monthly_saving >= 0.005 => (
                info.calc.monthly_saving,
                info.account_name,
                Some(info.calc.format_tooltip()),
                info.calc.upcoming_count,
            ),
            _ => (0.0, None, None, 0),
        };
    let max_surplus = compute_max_surplus_after_reserve(incoming_total, outgoing_total, yearly_bills_reserve);
    let target_amount = (savings_percentage as f32 / 100.0) * incoming_total;
    let total_allocated: f32 = items.iter().map(|it| it.monthly_amount).sum();
    let unallocated_amount = target_amount - total_allocated;

    // Previous plans (archived)
    let previous_rows = sqlx::query(
        r#"
        SELECT sp.id, sp.name, sp.savingspercentage, COALESCE(sp.createdat, 0) AS createdat,
               (SELECT COUNT(*) FROM savings_plan_item spi WHERE spi.savings_plan_id = sp.id AND spi.archived = false) AS items_count
        FROM savings_plan sp
        WHERE (sp.userid = $1 OR sp.user_id = $1)
          AND sp.archived = true
        ORDER BY sp.createdat DESC NULLS LAST
        LIMIT 10
        "#,
    )
    .bind(&resolved)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let previous_plans = previous_rows
        .into_iter()
        .map(|r| SavingsPlanSummaryDto {
            id: r.get("id"),
            name: r.get("name"),
            savings_percentage: r.get("savingspercentage"),
            created_at: r.get("createdat"),
            items_count: r.get("items_count"),
        })
        .collect();

    let mut dto = SavingsPlanDto {
        id: plan_id,
        user_id: resolved,
        name,
        savings_percentage,
        incoming_total: (incoming_total * 100.0).round() / 100.0,
        outgoing_total: (outgoing_total * 100.0).round() / 100.0,
        yearly_bills_reserve: (yearly_bills_reserve * 100.0).round() / 100.0,
        yearly_bills_reserve_account,
        yearly_bills_reserve_tooltip,
        yearly_bills_count,
        cycle_yearly_bills_coverage,
        is_payday_today,
        planning_for_next_payday,
        today_payday_label,
        next_payday_label,
        target_amount: (target_amount * 100.0).round() / 100.0,
        total_allocated: (total_allocated * 100.0).round() / 100.0,
        unallocated_amount: (unallocated_amount * 100.0).round() / 100.0,
        max_surplus: (max_surplus * 100.0).round() / 100.0,
        items,
        previous_plans,
        living_off_savings_active: false,
    };

    if income_ctx.is_living_off_savings {
        apply_living_off_savings_to_savings_plan_dto(
            &mut dto,
            income_ctx.spending_plan_total.to_pounds_f32(),
        );
    }

    Ok(dto)
}

// -------------------------------------------------------------
// JSON API Handlers
// -------------------------------------------------------------

pub async fn get_savings_plan_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<SavingsPlanQuery>,
) -> Result<Json<SavingsPlanDto>, (StatusCode, String)> {
    let user_id = q.get_user_id();
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let time_travel_as_of = if is_time_travel { Some(today) } else { None };
    get_or_create_active_plan_for_date_as_of(
        &state.pool,
        &user_id,
        today,
        q.plan_for.as_deref(),
        time_travel_as_of,
    )
    .await
    .map(Json)
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn create_savings_plan_item_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<CreateItemPayload>,
) -> Result<Json<SavingsPlanItemDto>, (StatusCode, String)> {
    let user_id = crate::pot::get_user_id_from_headers_or_default(&headers, payload.user_id.as_deref());
    let plan = get_or_create_active_plan(&state.pool, &user_id)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let plan_id = payload.plan_id.unwrap_or(plan.id);
    let target_amount = payload.target_amount.unwrap_or(0.0);
    let monthly_amount = payload.monthly_amount.unwrap_or(0.0);
    let item_type = match payload.item_type.as_deref() {
        Some("SAVINGS") | Some("SAVINGS_TARGET") => "SAVINGS_TARGET".to_string(),
        Some("DEBT_PAYOFF") => "DEBT_PAYOFF".to_string(),
        _ => "SAVINGS_TARGET".to_string(),
    };
    let account_id = match payload.account_id {
        Some(id) if id > 0 => Some(id),
        _ => None,
    };
    let new_priority = payload.priority.unwrap_or_else(|| (plan.items.len() + 1) as i32);
    let now_ms = chrono::Utc::now().timestamp_millis();

    let row = sqlx::query(
        r#"
        INSERT INTO savings_plan_item (
            id, savings_plan_id, name, type, account_id, targetamount, target_amount,
            monthlyamount, monthly_amount, priority, locked, archived, created_at, updated_at
        )
        VALUES (nextval('hibernate_sequence'), $1, $2, $3, $4, $5, $5, $6, $6, $7, false, false, $8, $8)
        RETURNING id, savings_plan_id, name, type, account_id, targetamount, monthlyamount, priority, locked, archived
        "#,
    )
    .bind(plan_id)
    .bind(&payload.name)
    .bind(&item_type)
    .bind(account_id)
    .bind(target_amount)
    .bind(monthly_amount)
    .bind(new_priority)
    .bind(now_ms)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(SavingsPlanItemDto {
        id: row.get("id"),
        savings_plan_id: row.get("savings_plan_id"),
        name: row.get("name"),
        item_type: row.get("type"),
        account_id: row.get("account_id"),
        account_name: None,
        account_type: None,
        account_limit: None,
        current_balance: None,
        debt_owed: 0.0,
        remaining_to_target: 0.0,
        rough_months: None,
        target_amount: row.get("targetamount"),
        monthly_amount: row.get("monthlyamount"),
        priority: row.get("priority"),
        locked: row.get("locked"),
        archived: row.get("archived"),
    }))
}

pub async fn move_item_up_api(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Query(q): Query<SavingsPlanQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, q.user_id.as_deref());
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let plan = get_or_create_active_plan(&state.pool, &user_id)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let idx = plan.items.iter().position(|it| it.id == id).ok_or_else(|| {
        (StatusCode::FORBIDDEN, format!("Access denied: Item #{} not found in user plan", id))
    })?;

    if idx > 0 {
        let prev = &plan.items[idx - 1];
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
            .bind(prev.priority)
            .bind(id)
            .bind(plan.id)
            .execute(&state.pool)
            .await;
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
            .bind(plan.items[idx].priority)
            .bind(prev.id)
            .bind(plan.id)
            .execute(&state.pool)
            .await;
    }

    Ok(Json(serde_json::json!({ "success": true, "moved": id, "direction": "up" })))
}

pub async fn move_item_down_api(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Query(q): Query<SavingsPlanQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, q.user_id.as_deref());
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let plan = get_or_create_active_plan(&state.pool, &user_id)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let idx = plan.items.iter().position(|it| it.id == id).ok_or_else(|| {
        (StatusCode::FORBIDDEN, format!("Access denied: Item #{} not found in user plan", id))
    })?;

    if idx + 1 < plan.items.len() {
        let next = &plan.items[idx + 1];
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
            .bind(next.priority)
            .bind(id)
            .bind(plan.id)
            .execute(&state.pool)
            .await;
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
            .bind(plan.items[idx].priority)
            .bind(next.id)
            .bind(plan.id)
            .execute(&state.pool)
            .await;
    }

    Ok(Json(serde_json::json!({ "success": true, "moved": id, "direction": "down" })))
}

pub async fn toggle_lock_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<SavingsPlanQuery>,
) -> Result<Json<SavingsPlanItemDto>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, q.user_id.as_deref());
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        UPDATE savings_plan_item
        SET locked = NOT COALESCE(locked, false), updated_at = $3
        WHERE id = $1
          AND savings_plan_id IN (SELECT id FROM savings_plan WHERE userid = $2 OR user_id = $2)
        RETURNING id, savings_plan_id, name, type, account_id, targetamount, monthlyamount, priority, locked, archived
        "#,
    )
    .bind(id)
    .bind(&user_id)
    .bind(now_ms)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let row = crate::authz::Authz::verify_ownership(row, "Savings Plan Item", id)?;

    Ok(Json(SavingsPlanItemDto {
        id: row.get("id"),
        savings_plan_id: row.get("savings_plan_id"),
        name: row.get("name"),
        item_type: row.get("type"),
        account_id: row.get("account_id"),
        account_name: None,
        account_type: None,
        account_limit: None,
        current_balance: None,
        debt_owed: 0.0,
        remaining_to_target: 0.0,
        rough_months: None,
        target_amount: row.get("targetamount"),
        monthly_amount: row.get("monthlyamount"),
        priority: row.get("priority"),
        locked: row.get("locked"),
        archived: row.get("archived"),
    }))
}

pub async fn delete_item_api(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Query(q): Query<SavingsPlanQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, q.user_id.as_deref());
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let plan = get_or_create_active_plan(&state.pool, &user_id)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let deleted_item = plan.items.iter().find(|it| it.id == id).ok_or_else(|| {
        (StatusCode::FORBIDDEN, format!("Access denied: Item #{} not found in user plan", id))
    })?;
    let amount_to_roll_over = deleted_item.monthly_amount;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let res = sqlx::query("UPDATE savings_plan_item SET archived = true, archived_at = $1, updated_at = $1, monthlyamount = 0.0, monthly_amount = 0.0 WHERE id = $2 AND savings_plan_id = $3")
        .bind(now_ms)
        .bind(id)
        .bind(plan.id)
        .execute(&state.pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    crate::authz::Authz::verify_affected(res.rows_affected(), "Savings Plan Item", id)?;

    let remaining_items: Vec<_> = plan.items.into_iter().filter(|it| it.id != id).collect();
    if !remaining_items.is_empty() {
        let top_id = remaining_items[0].id;
        let new_top_amount = remaining_items[0].monthly_amount + amount_to_roll_over;
        let _ = sqlx::query("UPDATE savings_plan_item SET monthlyamount = $1, monthly_amount = $1 WHERE id = $2 AND savings_plan_id = $3")
            .bind(new_top_amount)
            .bind(top_id)
            .bind(plan.id)
            .execute(&state.pool)
            .await;

        for (new_pri, item) in remaining_items.iter().enumerate() {
            let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
                .bind((new_pri + 1) as i32)
                .bind(item.id)
                .bind(plan.id)
                .execute(&state.pool)
                .await;
        }
    }

    Ok(Json(serde_json::json!({ "success": true, "deleted": id })))
}

// -------------------------------------------------------------
// HTML Form / Page Handlers (Form submissions matching Java routes)
// -------------------------------------------------------------

/// HTML forms submit empty inputs as `""`; treat those (and whitespace) as "not provided"
/// instead of failing to parse a number.
fn empty_as_none<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let raw: Option<String> = Option::deserialize(d)?;
    match raw {
        None => Ok(None),
        Some(v) if v.trim().is_empty() => Ok(None),
        Some(v) => v.trim().parse::<T>().map(Some).map_err(serde::de::Error::custom),
    }
}

#[derive(Debug, Deserialize)]
pub struct FormAddItem {
    pub name: String,
    pub r#type: Option<String>,
    #[serde(rename = "targetAmount", default, deserialize_with = "empty_as_none")]
    pub target_amount: Option<f32>,
    #[serde(rename = "monthlyAmount", default, deserialize_with = "empty_as_none")]
    pub monthly_amount: Option<f32>,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub priority: Option<i32>,
    #[serde(rename = "accountId", default, deserialize_with = "empty_as_none")]
    pub account_id: Option<i64>,
}

impl FormAddItem {
    /// The "-- Select Account --" option posts `0`; that is "no account", not a foreign key.
    pub fn linked_account_id(&self) -> Option<i64> {
        self.account_id.filter(|id| *id > 0)
    }

    /// `SAVINGS` is accepted as an alias; anything unknown falls back to a savings target.
    pub fn normalized_type(&self) -> &'static str {
        match self.r#type.as_deref() {
            Some("DEBT_PAYOFF") => "DEBT_PAYOFF",
            _ => "SAVINGS_TARGET",
        }
    }
}

/// Moves `moving_id` to 1-based `new_priority` within `ordered_ids` (current queue order) and
/// returns the full renumbered queue as `(id, priority)`, shifting the others cleanly.
pub fn reorder_priorities(ordered_ids: &[i64], moving_id: i64, new_priority: i32) -> Vec<(i64, i32)> {
    let mut ids: Vec<i64> = ordered_ids.iter().copied().filter(|i| *i != moving_id).collect();
    if ordered_ids.contains(&moving_id) {
        let pos = (new_priority.max(1) as usize - 1).min(ids.len());
        ids.insert(pos, moving_id);
    }
    ids.into_iter().enumerate().map(|(i, id)| (id, (i + 1) as i32)).collect()
}

#[derive(Debug, Deserialize)]
pub struct FormUpdatePercentage {
    #[serde(rename = "planId")]
    pub plan_id: Option<i64>,
    #[serde(rename = "savingsPercentage")]
    pub savings_percentage: i32,
    #[serde(rename = "planFor")]
    pub plan_for: Option<String>,
}

pub async fn get_active_monthly_pot(pool: &PgPool, user_id: &str) -> Option<MonthlyPotInfoDto> {
    let resolved = resolve_user_id(pool, user_id).await;

    let pot_row = sqlx::query(
        r#"
        SELECT p.id, p.spending_plan_name, p.spending_plan_food, p.spending_plan_fuel,
               p.spending_plan_transport, p.spending_plan_fun, p.spending_plan_sections_json,
               p.food_account_id, p.fun_account_id, p.fuel_account_id, p.transport_account_id
        FROM pot p
        WHERE (p.userid = $1 OR p.user_id = $1)
          AND (p.archived IS NULL OR p.archived = false)
          AND p.type = 'MONTHLY'
        ORDER BY p.createdat DESC NULLS LAST, p.id DESC
        LIMIT 1
        "#,
    )
    .bind(&resolved)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;

    let pot_id: i64 = pot_row.get("id");
    let name: Option<String> = pot_row.get("spending_plan_name");
    let sp_sections_json: Option<String> = pot_row.get("spending_plan_sections_json");
    let sp_food: Option<f32> = pot_row.get("spending_plan_food");
    let sp_fuel: Option<f32> = pot_row.get("spending_plan_fuel");
    let sp_trans: Option<f32> = pot_row.get("spending_plan_transport");
    let sp_fun: Option<f32> = pot_row.get("spending_plan_fun");

    let mut budget = 0.0f32;
    let mut parsed_sections = false;

    if let Some(ref j) = sp_sections_json {
        if let Ok(parsed) = serde_json::from_str::<Vec<serde_json::Value>>(j) {
            if !parsed.is_empty() {
                parsed_sections = true;
                for s in parsed {
                    let amount = s.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    budget += amount;
                }
            }
        }
    }

    if !parsed_sections {
        budget = sp_food.unwrap_or(0.0) + sp_fuel.unwrap_or(0.0) + sp_trans.unwrap_or(0.0) + sp_fun.unwrap_or(0.0);
    }
    budget = ((budget * 100.0).round()) / 100.0;

    let acc_row = sqlx::query(
        r#"
        SELECT COALESCE(SUM(b.value), 0.0)::real AS total_balance, count(pa.account_id) AS acc_count
        FROM pot_accounts pa
        LEFT JOIN LATERAL (
            SELECT value
            FROM balance
            WHERE account_id = pa.account_id
              AND (archived IS NULL OR archived = false)
            ORDER BY timestamp DESC, id DESC
            LIMIT 1
        ) b ON true
        WHERE pa.pot_id = $1
        "#,
    )
    .bind(pot_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let pot_total_balance = acc_row
        .as_ref()
        .map(|r| r.get::<f32, _>("total_balance"))
        .unwrap_or(0.0);
    let accounts_count = acc_row
        .as_ref()
        .map(|r| r.get::<i64, _>("acc_count") as usize)
        .unwrap_or(0);

    Some(MonthlyPotInfoDto {
        id: pot_id,
        name,
        budget,
        pot_total_balance: ((pot_total_balance * 100.0).round()) / 100.0,
        accounts_count,
    })
}

pub async fn get_savings_plan_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<SavingsPlanQuery>,
) -> Result<Html<String>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, query.user_id.as_deref());
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let time_travel_as_of = if is_time_travel { Some(today) } else { None };
    let plan = get_or_create_active_plan_for_date_as_of(
        &state.pool,
        &raw_uid,
        today,
        query.plan_for.as_deref(),
        time_travel_as_of,
    )
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let monthly_pot = get_active_monthly_pot(&state.pool, &raw_uid).await;

    let accounts_rows = sqlx::query(
        r#"
        SELECT 
            id, 
            name, 
            type, 
            COALESCE((SELECT b.value FROM balance b WHERE b.account_id = account.id AND (b.archived IS NULL OR b.archived = false) ORDER BY b.timestamp DESC LIMIT 1), 0.0)::real AS balance, 
            COALESCE(account_limit, 0.0)::real AS limit
        FROM account
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        ORDER BY name ASC
        "#,
    )
    .bind(&plan.user_id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let accounts = accounts_rows
        .into_iter()
        .map(|r| AccountSimple {
            id: r.get("id"),
            name: r.get("name"),
            account_type: r.get("type"),
            balance: r.get("balance"),
            limit: r.get("limit"),
        })
        .collect();

    let tmpl = SavingsPlanTemplate {
        plan,
        accounts,
        editing: false,
        editing_item: None,
        monthly_pot,
    };
    tmpl.render()
        .map(Html)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn get_edit_savings_plan_item_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(item_id): axum::extract::Path<i64>,
) -> Result<Html<String>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let time_travel_as_of = if is_time_travel { Some(today) } else { None };
    let plan = get_or_create_active_plan_for_date_as_of(
        &state.pool,
        &raw_uid,
        today,
        None,
        time_travel_as_of,
    )
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let monthly_pot = get_active_monthly_pot(&state.pool, &raw_uid).await;

    let editing_item = plan.items.iter().find(|i| i.id == item_id).cloned();
    let editing = editing_item.is_some();

    let accounts_rows = sqlx::query(
        r#"
        SELECT 
            id, 
            name, 
            type, 
            COALESCE((SELECT b.value FROM balance b WHERE b.account_id = account.id AND (b.archived IS NULL OR b.archived = false) ORDER BY b.timestamp DESC LIMIT 1), 0.0)::real AS balance, 
            COALESCE(account_limit, 0.0)::real AS limit
        FROM account
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        ORDER BY name ASC
        "#,
    )
    .bind(&plan.user_id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let accounts = accounts_rows
        .into_iter()
        .map(|r| AccountSimple {
            id: r.get("id"),
            name: r.get("name"),
            account_type: r.get("type"),
            balance: r.get("balance"),
            limit: r.get("limit"),
        })
        .collect();

    let tmpl = SavingsPlanTemplate {
        plan,
        accounts,
        editing,
        editing_item,
        monthly_pot,
    };
    tmpl.render()
        .map(Html)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn update_item_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(item_id): axum::extract::Path<i64>,
    Form(form): Form<FormAddItem>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let existing = plan.items.iter().find(|i| i.id == item_id).ok_or_else(|| {
        (StatusCode::FORBIDDEN, format!("Access denied: Item #{} not found in user plan", item_id))
    })?;

    let target_amount = form.target_amount.unwrap_or(0.0).max(0.0);
    let monthly_amount = form.monthly_amount.unwrap_or(existing.monthly_amount).max(0.0);
    let account_id = form.linked_account_id();
    let item_type = form.normalized_type();

    // Both the legacy (targetamount/monthlyamount) and snake_case columns are kept in sync;
    // the plan loader reads the legacy ones, so writing only snake_case silently loses edits.
    let res = sqlx::query(
        r#"
        UPDATE savings_plan_item
        SET name = $1, type = $2, account_id = $3,
            targetamount = $4, target_amount = $4,
            monthlyamount = $5, monthly_amount = $5
        WHERE id = $6 AND savings_plan_id = $7
        "#,
    )
    .bind(&form.name)
    .bind(item_type)
    .bind(account_id)
    .bind(target_amount)
    .bind(monthly_amount)
    .bind(item_id)
    .bind(plan.id)
    .execute(&state.pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    crate::authz::Authz::verify_affected(res.rows_affected(), "Savings Plan Item", item_id)?;

    if let Some(new_priority) = form.priority {
        let order: Vec<i64> = plan.items.iter().map(|i| i.id).collect();
        for (id, pri) in reorder_priorities(&order, item_id, new_priority) {
            let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2 AND savings_plan_id = $3")
                .bind(pri)
                .bind(id)
                .bind(plan.id)
                .execute(&state.pool)
                .await;
        }
    }

    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn add_item_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(form): Form<FormAddItem>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let payload = CreateItemPayload {
        name: form.name,
        item_type: form.r#type,
        target_amount: form.target_amount,
        monthly_amount: form.monthly_amount,
        priority: form.priority,
        account_id: form.account_id,
        user_id: Some(raw_uid),
        plan_id: None,
    };

    let _ = create_savings_plan_item_api(State(state), headers, Json(payload)).await?;
    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn move_up_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let q = SavingsPlanQuery { user_id: Some(raw_uid), plan_for: None };
    let _ = move_item_up_api(State(state), Path(id), headers, Query(q)).await;
    Ok(Redirect::to(&format!("/savingsPlan#savings-item-{}", id)))
}

pub async fn move_down_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let q = SavingsPlanQuery { user_id: Some(raw_uid), plan_for: None };
    let _ = move_item_down_api(State(state), Path(id), headers, Query(q)).await;
    Ok(Redirect::to(&format!("/savingsPlan#savings-item-{}", id)))
}

pub async fn move_to_top_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(target_item) = plan.items.iter().find(|it| it.id == id) {
        let old_priority = target_item.priority;
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = 1 WHERE id = $1")
            .bind(id)
            .execute(&state.pool)
            .await;

        for it in plan.items.iter().filter(|it| it.id != id && it.priority < old_priority) {
            let _ = sqlx::query("UPDATE savings_plan_item SET priority = priority + 1 WHERE id = $1")
                .bind(it.id)
                .execute(&state.pool)
                .await;
        }
    }

    Ok(Redirect::to(&format!("/savingsPlan#savings-item-{}", id)))
}

pub async fn move_to_bottom_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let max_priority = plan.items.len() as i32;
    if let Some(target_item) = plan.items.iter().find(|it| it.id == id) {
        let old_priority = target_item.priority;
        let _ = sqlx::query("UPDATE savings_plan_item SET priority = $1 WHERE id = $2")
            .bind(max_priority)
            .bind(id)
            .execute(&state.pool)
            .await;

        for it in plan.items.iter().filter(|it| it.id != id && it.priority > old_priority) {
            let _ = sqlx::query("UPDATE savings_plan_item SET priority = priority - 1 WHERE id = $1")
                .bind(it.id)
                .execute(&state.pool)
                .await;
        }
    }

    Ok(Redirect::to(&format!("/savingsPlan#savings-item-{}", id)))
}

pub async fn toggle_lock_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let q = SavingsPlanQuery { user_id: Some(raw_uid), plan_for: None };
    let _ = toggle_lock_api(State(state), headers, Path(id), Query(q)).await;
    Ok(Redirect::to(&format!("/savingsPlan#savings-item-{}", id)))
}

pub async fn update_percentage_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(form): Form<FormUpdatePercentage>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if plan.living_off_savings_active {
        return Ok(Redirect::to("/savingsPlan"));
    }

    let plan_id = form.plan_id.unwrap_or(plan.id);
    let new_percent = form.savings_percentage.clamp(0, 100);

    let _ = sqlx::query("UPDATE savings_plan SET savingspercentage = $1 WHERE id = $2")
        .bind(new_percent)
        .bind(plan_id)
        .execute(&state.pool)
        .await;

    let incoming = plan.incoming_total;
    let new_target_pot = (new_percent as f32 / 100.0) * incoming;

    let mut items = plan.items;
    scale_items_proportionally(&mut items, new_target_pot);

    for it in &items {
        let _ = sqlx::query("UPDATE savings_plan_item SET monthlyamount = $1, monthly_amount = $1 WHERE id = $2")
            .bind(it.monthly_amount)
            .bind(it.id)
            .execute(&state.pool)
            .await;
    }

    let redirect_url = if form.plan_for.as_deref() == Some("next") {
        "/savingsPlan?for=next"
    } else {
        "/savingsPlan"
    };
    Ok(Redirect::to(redirect_url))
}

pub async fn balance_evenly_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(_plan_id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if plan.living_off_savings_active {
        return Ok(Redirect::to("/savingsPlan"));
    }

    let mut items = plan.items;
    balance_items_evenly(&mut items, plan.target_amount);

    for it in &items {
        let _ = sqlx::query("UPDATE savings_plan_item SET monthlyamount = $1, monthly_amount = $1 WHERE id = $2")
            .bind(it.monthly_amount)
            .bind(it.id)
            .execute(&state.pool)
            .await;
    }

    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn trim_deficit_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(_plan_id): Path<i64>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if plan.living_off_savings_active {
        return Ok(Redirect::to("/savingsPlan"));
    }

    let mut items = plan.items;
    trim_items_deficit(&mut items, plan.target_amount);

    for it in &items {
        let _ = sqlx::query("UPDATE savings_plan_item SET monthlyamount = $1, monthly_amount = $1 WHERE id = $2")
            .bind(it.monthly_amount)
            .bind(it.id)
            .execute(&state.pool)
            .await;
    }

    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

async fn load_account_simples(pool: &PgPool, user_id: &str) -> Vec<AccountSimple> {
    sqlx::query(
        r#"
        SELECT id, name, type,
            COALESCE((SELECT b.value FROM balance b WHERE b.account_id = account.id AND (b.archived IS NULL OR b.archived = false) ORDER BY b.timestamp DESC LIMIT 1), 0.0)::real AS balance,
            COALESCE(account_limit, 0.0)::real AS limit
        FROM account
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        ORDER BY name ASC
        "#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|r| AccountSimple {
        id: r.get("id"),
        name: r.get("name"),
        account_type: r.get("type"),
        balance: r.get("balance"),
        limit: r.get("limit"),
    })
    .collect()
}

async fn add_debt_candidates(
    pool: &PgPool,
    plan: &SavingsPlanDto,
    candidates: Vec<DebtCandidate>,
) -> Result<(), (StatusCode, String)> {
    let mut priority = plan.items.len() as i32;
    let now_ms = chrono::Utc::now().timestamp_millis();
    for c in candidates {
        priority += 1;
        sqlx::query(
            r#"
            INSERT INTO savings_plan_item (
                id, savings_plan_id, name, type, account_id, targetamount, target_amount,
                monthlyamount, monthly_amount, priority, locked, archived, created_at, updated_at
            )
            VALUES (nextval('hibernate_sequence'), $1, $2, 'DEBT_PAYOFF', $3, $4, $4, 0.0, 0.0, $5, false, false, $6, $6)
            "#,
        )
        .bind(plan.id)
        .bind(&c.name)
        .bind(c.account_id)
        .bind(c.debt)
        .bind(priority)
        .bind(now_ms)
        .execute(pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    Ok(())
}

pub async fn add_all_overdrafts_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let accounts = load_account_simples(&state.pool, &plan.user_id).await;
    let linked: Vec<i64> = plan.items.iter().filter_map(|i| i.account_id).collect();
    add_debt_candidates(&state.pool, &plan, select_overdraft_candidates(&accounts, &linked)).await?;
    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn add_all_credit_cards_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let accounts = load_account_simples(&state.pool, &plan.user_id).await;
    let linked: Vec<i64> = plan.items.iter().filter_map(|i| i.account_id).collect();
    add_debt_candidates(&state.pool, &plan, select_credit_card_candidates(&accounts, &linked)).await?;
    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn save_allocations_form_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(_plan_id): Path<i64>,
    Form(form): Form<std::collections::HashMap<String, String>>,
) -> Result<Redirect, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let plan = get_or_create_active_plan(&state.pool, &raw_uid)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if plan.living_off_savings_active {
        return Ok(Redirect::to("/savingsPlan"));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    for (item_id, amount) in parse_allocation_amounts(&form) {
        // Only items belonging to the caller's own active plan may be updated.
        if plan.items.iter().any(|it| it.id == item_id) {
            sqlx::query("UPDATE savings_plan_item SET monthlyamount = $1, monthly_amount = $1, updated_at = $2 WHERE id = $3 AND savings_plan_id = $4")
                .bind(amount)
                .bind(now_ms)
                .bind(item_id)
                .bind(plan.id)
                .execute(&state.pool)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
    }
    Ok(Redirect::to("/savingsPlan#sliced-items-card"))
}

pub async fn bin_item_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Response, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let q = SavingsPlanQuery { user_id: Some(raw_uid), plan_for: None };
    let _ = delete_item_api(State(state), Path(id), headers.clone(), Query(q)).await?;
    Ok(crate::mutation_redirect_or_json(&headers, "/savingsPlan#sliced-items-card"))
}

pub async fn bin_plan_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Response, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let res = sqlx::query("UPDATE savings_plan SET archived = true, archived_at = $1, updated_at = $1 WHERE id = $2 AND (userid = $3 OR user_id = $3)")
        .bind(now_ms)
        .bind(id)
        .bind(&user_id)
        .execute(&state.pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    crate::authz::Authz::verify_affected(res.rows_affected(), "Savings Plan", id)?;

    Ok(crate::mutation_redirect_or_json(&headers, "/savingsPlan"))
}

// -------------------------------------------------------------
// Unit Tests (Translating Java SavingsPlanTest.java)
// -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_credit_payoff_calculates_rough_months() {
        // Limit: 2000, Available balance: 1400 -> Debt: 600
        let debt = calculate_debt_owed(Some("CREDIT"), Some(2000.0), Some(1400.0), 0.0);
        assert_eq!(debt, 600.0);
        // 600 / 200 = 3 months
        let months = calculate_rough_months_to_payoff(debt, 200.0);
        assert_eq!(months, Some(3));
    }

    #[test]
    fn test_credit_payoff_rounds_up_fractional_months() {
        // Limit: 1000, Available balance: 650 -> Debt: 350
        let debt = calculate_debt_owed(Some("CREDIT"), Some(1000.0), Some(650.0), 0.0);
        assert_eq!(debt, 350.0);
        // 350 / 150 = 2.333... -> 3 months
        let months = calculate_rough_months_to_payoff(debt, 150.0);
        assert_eq!(months, Some(3));
    }

    #[test]
    fn test_credit_payoff_when_already_paid_off_returns_zero_months() {
        // Limit: 1000, Available balance: 1000 -> Debt: 0
        let debt = calculate_debt_owed(Some("CREDIT"), Some(1000.0), Some(1000.0), 0.0);
        assert_eq!(debt, 0.0);
        let months = calculate_rough_months_to_payoff(debt, 100.0);
        assert_eq!(months, Some(0));
    }

    #[test]
    fn test_credit_payoff_without_monthly_allocation_returns_none() {
        let debt = calculate_debt_owed(Some("CREDIT"), Some(1000.0), Some(700.0), 0.0);
        assert_eq!(debt, 300.0);
        let months = calculate_rough_months_to_payoff(debt, 0.0);
        assert_eq!(months, None);
    }

    #[test]
    fn test_savings_target_calculates_rough_months() {
        // Current balance: 250, Target: 1000 -> Remaining: 750
        let remaining = calculate_remaining_to_target(Some(250.0), 1000.0);
        assert_eq!(remaining, 750.0);
        // 750 / 250 = 3 months
        let months = calculate_rough_months_to_target(remaining, 250.0, 1000.0);
        assert_eq!(months, Some(3));
    }

    #[test]
    fn test_savings_target_when_achieved_returns_zero_months() {
        let remaining = calculate_remaining_to_target(Some(1200.0), 1000.0);
        assert_eq!(remaining, 0.0);
        let months = calculate_rough_months_to_target(remaining, 200.0, 1000.0);
        assert_eq!(months, Some(0));
    }

    #[test]
    fn test_debit_overdraft_payoff_calculates_debt_and_rough_months() {
        // Debit account with £500 overdraft limit, currently at -£300 balance
        let debt = calculate_debt_owed(Some("DEBIT"), Some(500.0), Some(-300.0), 0.0);
        assert_eq!(debt, 300.0);
        let months = calculate_rough_months_to_payoff(debt, 100.0);
        assert_eq!(months, Some(3));
    }

    #[test]
    fn test_debit_positive_balance_has_zero_debt_owed() {
        let debt = calculate_debt_owed(Some("DEBIT"), Some(500.0), Some(250.0), 0.0);
        assert_eq!(debt, 0.0);
        let months = calculate_rough_months_to_payoff(debt, 50.0);
        assert_eq!(months, Some(0));
    }

    #[test]
    fn test_scale_items_proportionally_preserves_weights() {
        let mut items = vec![
            SavingsPlanItemDto {
                id: 1,
                savings_plan_id: 1,
                name: "Credit Card".to_string(),
                item_type: "DEBT_PAYOFF".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 500.0,
                remaining_to_target: 0.0,
                rough_months: Some(2),
                target_amount: 0.0,
                monthly_amount: 100.0,
                priority: 1,
                locked: false,
                archived: false,
            },
            SavingsPlanItemDto {
                id: 2,
                savings_plan_id: 1,
                name: "Holiday Pot".to_string(),
                item_type: "SAVINGS_TARGET".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 0.0,
                remaining_to_target: 1000.0,
                rough_months: Some(4),
                target_amount: 1000.0,
                monthly_amount: 300.0,
                priority: 2,
                locked: false,
                archived: false,
            },
        ];

        // Total allocated = 400. Item 1 has 25% share, Item 2 has 75% share.
        scale_items_proportionally(&mut items, 600.0);
        assert_eq!(items[0].monthly_amount, 150.0);
        assert_eq!(items[1].monthly_amount, 450.0);

        scale_items_proportionally(&mut items, 200.0);
        assert_eq!(items[0].monthly_amount, 50.0);
        assert_eq!(items[1].monthly_amount, 150.0);
    }

    #[test]
    fn test_balance_evenly_divides_target_pot() {
        let mut items = vec![
            SavingsPlanItemDto {
                id: 1,
                savings_plan_id: 1,
                name: "Item 1".to_string(),
                item_type: "SAVINGS_TARGET".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 0.0,
                remaining_to_target: 500.0,
                rough_months: None,
                target_amount: 500.0,
                monthly_amount: 50.0,
                priority: 1,
                locked: false,
                archived: false,
            },
            SavingsPlanItemDto {
                id: 2,
                savings_plan_id: 1,
                name: "Item 2".to_string(),
                item_type: "SAVINGS_TARGET".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 0.0,
                remaining_to_target: 500.0,
                rough_months: None,
                target_amount: 500.0,
                monthly_amount: 150.0,
                priority: 2,
                locked: false,
                archived: false,
            },
        ];

        balance_items_evenly(&mut items, 400.0);
        assert_eq!(items[0].monthly_amount, 200.0);
        assert_eq!(items[1].monthly_amount, 200.0);
    }

    #[test]
    fn test_trim_deficit_removes_from_lower_priority() {
        let mut items = vec![
            SavingsPlanItemDto {
                id: 1,
                savings_plan_id: 1,
                name: "High Priority P1".to_string(),
                item_type: "DEBT_PAYOFF".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 500.0,
                remaining_to_target: 0.0,
                rough_months: None,
                target_amount: 0.0,
                monthly_amount: 300.0,
                priority: 1,
                locked: false,
                archived: false,
            },
            SavingsPlanItemDto {
                id: 2,
                savings_plan_id: 1,
                name: "Low Priority P2".to_string(),
                item_type: "SAVINGS_TARGET".to_string(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: None,
                debt_owed: 0.0,
                remaining_to_target: 500.0,
                rough_months: None,
                target_amount: 500.0,
                monthly_amount: 200.0,
                priority: 2,
                locked: false,
                archived: false,
            },
        ];

        // Total allocated is 500. Target pot is 350. Deficit is 150.
        // It should trim 150 from P2 (low priority), leaving P1 untouched!
        trim_items_deficit(&mut items, 350.0);
        assert_eq!(items[0].monthly_amount, 300.0); // P1 intact
        assert_eq!(items[1].monthly_amount, 50.0);  // P2 trimmed from 200 down to 50
    }

    fn acct(id: i64, name: &str, t: &str, balance: f32, limit: f32) -> AccountSimple {
        AccountSimple { id, name: name.to_string(), account_type: t.to_string(), balance, limit }
    }

    #[test]
    fn test_overdraft_candidates_picks_overdrawn_debit_accounts() {
        let accounts = vec![
            acct(1, "Current", "DEBIT", -120.5, 500.0),
            acct(2, "Bills", "DEBIT_SHARED_BILLS", 40.0, 200.0),
            acct(3, "Card", "CREDIT", -10.0, 1000.0),
        ];
        let c = select_overdraft_candidates(&accounts, &[]);
        assert_eq!(c, vec![DebtCandidate { account_id: 1, name: "Current Overdraft".into(), debt: 120.5 }]);
    }

    #[test]
    fn test_overdraft_candidates_falls_back_to_overdraft_limit() {
        let accounts = vec![acct(1, "Current", "DEBIT", 10.0, 500.0), acct(2, "NoOD", "DEBIT", 10.0, 0.0)];
        let c = select_overdraft_candidates(&accounts, &[]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].debt, 500.0);
    }

    #[test]
    fn test_overdraft_candidates_skips_already_linked() {
        let accounts = vec![acct(1, "Current", "DEBIT", -50.0, 500.0)];
        assert!(select_overdraft_candidates(&accounts, &[1]).is_empty());
    }

    #[test]
    fn test_credit_card_candidates_debt_and_skips() {
        let accounts = vec![
            acct(1, "Barclaycard", "CREDIT", 1400.0, 2000.0),
            acct(2, "Paid off", "CREDIT", 1000.0, 1000.0),
            acct(3, "NoLimit", "CREDIT", 75.0, 0.0),
            acct(4, "Linked", "CREDIT", 0.0, 500.0),
            acct(5, "Debit", "DEBIT", -5.0, 0.0),
        ];
        let c = select_credit_card_candidates(&accounts, &[4]);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].account_id, c[0].debt), (1, 600.0));
        assert_eq!((c[1].account_id, c[1].debt), (3, 75.0));
    }

    #[test]
    fn test_allocate_max_amount_never_negative() {
        assert_eq!(allocate_max_amount(42.5), 42.5);
        assert_eq!(allocate_max_amount(-10.0), 0.0);
    }

    #[test]
    fn test_deduct_deficit_from_slice() {
        assert_eq!(deduct_deficit_from_slice(100.0, -30.0), 70.0);
        assert_eq!(deduct_deficit_from_slice(20.0, -30.0), 0.0);
        assert_eq!(deduct_deficit_from_slice(100.0, 15.0), 100.0);
    }

    #[test]
    fn test_parse_allocation_amounts() {
        let mut form = std::collections::HashMap::new();
        form.insert("amount_12".to_string(), "150.50".to_string());
        form.insert("amount_3".to_string(), "-5".to_string());
        form.insert("amount_x".to_string(), "10".to_string());
        form.insert("amount_7".to_string(), "abc".to_string());
        form.insert("csrfToken".to_string(), "t".to_string());
        assert_eq!(parse_allocation_amounts(&form), vec![(3, 0.0), (12, 150.5)]);
    }

    #[test]
    fn test_form_empty_numeric_fields_are_none() {
        let f: FormAddItem = serde_json::from_str(
            r#"{"name":"Holiday","type":"SAVINGS_TARGET","targetAmount":"","monthlyAmount":" 25.50 ","priority":"","accountId":"0"}"#,
        )
        .unwrap();
        assert_eq!(f.target_amount, None);
        assert_eq!(f.monthly_amount, Some(25.5));
        assert_eq!(f.priority, None);
        assert_eq!(f.linked_account_id(), None);
    }

    #[test]
    fn test_form_missing_fields_and_real_account() {
        let f: FormAddItem = serde_json::from_str(r#"{"name":"x","accountId":"42","targetAmount":"1000"}"#).unwrap();
        assert_eq!(f.linked_account_id(), Some(42));
        assert_eq!(f.target_amount, Some(1000.0));
        assert_eq!(f.monthly_amount, None);
        assert_eq!(f.normalized_type(), "SAVINGS_TARGET");
    }

    #[test]
    fn test_form_rejects_garbage_number() {
        assert!(serde_json::from_str::<FormAddItem>(r#"{"name":"x","targetAmount":"abc"}"#).is_err());
    }

    #[test]
    fn test_reorder_priorities_moves_and_shifts() {
        let order = [10, 20, 30, 40];
        assert_eq!(reorder_priorities(&order, 40, 1), vec![(40, 1), (10, 2), (20, 3), (30, 4)]);
        assert_eq!(reorder_priorities(&order, 10, 3), vec![(20, 1), (30, 2), (10, 3), (40, 4)]);
        assert_eq!(reorder_priorities(&order, 20, 99), vec![(10, 1), (30, 2), (40, 3), (20, 4)]);
        assert_eq!(reorder_priorities(&order, 20, 0), vec![(20, 1), (10, 2), (30, 3), (40, 4)]);
        assert_eq!(reorder_priorities(&order, 99, 2), vec![(10, 1), (20, 2), (30, 3), (40, 4)]);
    }

    #[test]
    fn test_snap_percent_for_budget() {
        let plan = SavingsPlanDto {
            id: 1,
            user_id: "demo".into(),
            name: "Test Plan".into(),
            savings_percentage: 10,
            incoming_total: 3000.0,
            outgoing_total: 1000.0,
            yearly_bills_reserve: 0.0,
            yearly_bills_reserve_account: None,
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 0,
            cycle_yearly_bills_coverage: Default::default(),
            is_payday_today: false,
            planning_for_next_payday: false,
            today_payday_label: String::new(),
            next_payday_label: String::new(),
            target_amount: 300.0,
            total_allocated: 300.0,
            unallocated_amount: 0.0,
            max_surplus: 2000.0,
            items: vec![],
            previous_plans: vec![],
            living_off_savings_active: false,
        };

        // If monthly pot budget is £1400: target pot = 2000 - 1400 = 600 => (600/3000)*100 = 20%
        assert_eq!(plan.snap_percent_for_budget(1400.0), 20);

        // If pot budget is £2000 (all surplus for living allowance): target pot = 0 => 0%
        assert_eq!(plan.snap_percent_for_budget(2000.0), 0);

        // If pot budget exceeds max surplus (e.g. £2500): target pot = 0 => 0%
        assert_eq!(plan.snap_percent_for_budget(2500.0), 0);

        // If pot budget is £0: target pot = 2000 => (2000/3000)*100 = 66% (max_percent)
        assert_eq!(plan.snap_percent_for_budget(0.0), 66);

        // Floor guarantee: when target_pot / incoming has fractional part >= 0.5%, snap must
        // floor (never round up) so breadline_month >= budget and /transfers never overshoots income!
        // target_pot = 2000 - 320 = 1680; 1680 / 3000 = 56.0% -> 56%
        // target_pot = 2000 - 332 = 1668; 1668 / 3000 = 55.6% -> must floor to 55% (breadline £350 >= £332), NOT 56% (breadline £320 < £332)!
        assert_eq!(plan.snap_percent_for_budget(332.0), 55);
    }

    #[test]
    fn test_monthly_pot_info_target_budget() {
        let pot_with_budget = MonthlyPotInfoDto {
            id: 10,
            name: Some("Gruelling".into()),
            budget: 216.67,
            pot_total_balance: 500.0,
            accounts_count: 2,
        };
        assert!(pot_with_budget.has_budget());
        assert_eq!(pot_with_budget.target_budget(), 216.67);

        let pot_no_budget = MonthlyPotInfoDto {
            id: 11,
            name: None,
            budget: 0.0,
            pot_total_balance: 350.0,
            accounts_count: 1,
        };
        assert!(!pot_no_budget.has_budget());
        assert_eq!(pot_no_budget.target_budget(), 350.0);
    }

    #[test]
    fn test_yearly_bills_reserve_reduces_max_surplus_slider_cap_and_breadline() {
        // Income: £3000, Direct outgoings: £700, Yearly Bills Reserve: £200
        // Max surplus before savings slider = 3000 - 700 - 200 = 2100 -> max_percent = 70% (instead of 76%)
        let max_surplus = compute_max_surplus_after_reserve(3000.0, 700.0, 200.0);
        assert_eq!(max_surplus, 2100.0);

        let plan = SavingsPlanDto {
            id: 1,
            user_id: "demo".into(),
            name: "Test Plan".into(),
            savings_percentage: 50,
            incoming_total: 3000.0,
            outgoing_total: 700.0,
            yearly_bills_reserve: 200.0,
            yearly_bills_reserve_account: Some("Yearly Bills Pot".into()),
            yearly_bills_reserve_tooltip: Some("• Insurance: £200.00/mo".into()),
            yearly_bills_count: 1,
            cycle_yearly_bills_coverage: Default::default(),
            is_payday_today: false,
            planning_for_next_payday: false,
            today_payday_label: String::new(),
            next_payday_label: String::new(),
            target_amount: 1500.0,
            total_allocated: 1500.0,
            unallocated_amount: 0.0,
            max_surplus,
            items: vec![],
            previous_plans: vec![],
            living_off_savings_active: false,
        };

        assert_eq!(plan.max_percent(), 70);
        // Living allowance = 2100 - 1500 = 600 (reflects both outgoings and Yearly Bills Reserve!)
        assert_eq!(plan.breadline_month(), 600.0);
        assert!(plan.has_yearly_bills_reserve());
        assert!(!plan.is_percentage_over_max());
        // Snap for £900 monthly pot budget: target = 2100 - 900 = 1200 => 40%
        assert_eq!(plan.snap_percent_for_budget(900.0), 40);
    }

    #[test]
    fn test_resolve_savings_plan_target_date_supports_next_payday_planning_on_payday() {
        let nov_30 = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let dec_31 = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let dec_1 = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();

        // Payday morning (default): evaluates as of today (30 Nov)
        let (eff_today, is_pd, is_next, today_lbl, next_lbl) =
            resolve_savings_plan_target_date(nov_30, 31, None);
        assert_eq!(eff_today, nov_30);
        assert!(is_pd);
        assert!(!is_next);
        assert_eq!(today_lbl, "30 Nov");
        assert_eq!(next_lbl, "31 Dec");

        // Payday afternoon ("for=next"): evaluates as of next payday (31 Dec)
        let (eff_next, is_pd2, is_next2, _, _) =
            resolve_savings_plan_target_date(nov_30, 31, Some("next"));
        assert_eq!(eff_next, dec_31);
        assert!(is_pd2);
        assert!(is_next2);

        // Verify zero Dec 1 jump after topping up today's share on Nov 30 afternoon:
        // April bill £402.35 over 5 paydays (Nov 30..Mar 31) = £80.47/mo.
        // After topping up £80.47 on Nov 30, balance is £80.47, remaining deficit £321.88 over 4 paydays = £80.47!
        let april_bill = crate::models::Outgoing {
            id: 1,
            name: "Home Insurance".to_string(),
            cost: 402.35,
            outgoing_day: 21,
            outgoing_month: Some(4),
            year_interval: Some(1),
            starting_year: Some(2026),
            bill: Some(true),
            rent: Some(false),
            hidden_from_total: Some(false),
            paused: Some(false),
            pause_reason: None,
            paused_at: None,
            user_id: "jason".to_string(),
            account_id: Some(1),
            account_name: None,
            account_type: None,
            archived: Some(false),
        };
        let next_mode_calc = crate::models::calculate_yearly_bills_monthly_saving(
            eff_next,
            31,
            &[april_bill.clone()],
            80.47,
        );
        let dec_1_calc = crate::models::calculate_yearly_bills_monthly_saving(
            dec_1,
            31,
            &[april_bill],
            80.47,
        );
        assert_eq!(next_mode_calc.monthly_saving, 80.47);
        assert_eq!(next_mode_calc.monthly_saving, dec_1_calc.monthly_saving);

        // Non-payday (Dec 1): toggle is hidden and always evaluates as of today
        let (eff_non_pd, is_pd3, is_next3, _, _) =
            resolve_savings_plan_target_date(dec_1, 31, Some("next"));
        assert_eq!(eff_non_pd, dec_1);
        assert!(!is_pd3);
        assert!(!is_next3);
    }

    #[test]
    fn test_savings_plan_paused_in_living_off_savings() {
        let mut dto = SavingsPlanDto {
            id: 42,
            user_id: "demo".into(),
            name: "Monthly Savings Plan".into(),
            savings_percentage: 25,
            incoming_total: 2800.0,
            outgoing_total: 1200.0,
            yearly_bills_reserve: 150.0,
            yearly_bills_reserve_account: Some("Yearly Bills".into()),
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 2,
            cycle_yearly_bills_coverage: Default::default(),
            is_payday_today: false,
            planning_for_next_payday: false,
            today_payday_label: String::new(),
            next_payday_label: String::new(),
            target_amount: 700.0,
            total_allocated: 700.0,
            unallocated_amount: 0.0,
            max_surplus: 1450.0,
            items: vec![SavingsPlanItemDto {
                id: 1,
                savings_plan_id: 42,
                name: "Emergency Fund".into(),
                item_type: "SAVINGS_TARGET".into(),
                account_id: Some(10),
                account_name: Some("Savings".into()),
                account_type: Some("SHORT_TERM_SAVINGS".into()),
                account_limit: None,
                current_balance: Some(1000.0),
                debt_owed: 0.0,
                remaining_to_target: 4000.0,
                rough_months: Some(6),
                target_amount: 5000.0,
                monthly_amount: 700.0,
                priority: 1,
                locked: false,
                archived: false,
            }],
            previous_plans: vec![],
            living_off_savings_active: false,
        };

        apply_living_off_savings_to_savings_plan_dto(&mut dto, 800.0);

        assert!(dto.living_off_savings_active);
        assert_eq!(dto.savings_percentage, 0);
        assert_eq!(dto.target_amount, 0.0);
        assert_eq!(dto.unallocated_amount, 0.0);
        assert_eq!(dto.max_surplus, 800.0);
        assert_eq!(dto.breadline_month(), 800.0);
        assert!(!dto.is_overallocated());
        assert!(!dto.is_percentage_over_max());
        assert_eq!(dto.items.len(), 1);
        assert_eq!(dto.items[0].monthly_amount, 700.0);
    }

    #[test]
    fn test_savings_plan_template_renders_paused_banner_when_active_and_normal_when_inactive() {
        let base_plan = SavingsPlanDto {
            id: 7,
            user_id: "demo".into(),
            name: "Monthly Savings Plan".into(),
            savings_percentage: 25,
            incoming_total: 2800.0,
            outgoing_total: 1200.0,
            yearly_bills_reserve: 150.0,
            yearly_bills_reserve_account: None,
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 0,
            cycle_yearly_bills_coverage: Default::default(),
            is_payday_today: false,
            planning_for_next_payday: false,
            today_payday_label: String::new(),
            next_payday_label: String::new(),
            target_amount: 700.0,
            total_allocated: 700.0,
            unallocated_amount: 0.0,
            max_surplus: 1450.0,
            items: vec![SavingsPlanItemDto {
                id: 1,
                savings_plan_id: 7,
                name: "Emergency Fund".into(),
                item_type: "SAVINGS_TARGET".into(),
                account_id: None,
                account_name: None,
                account_type: None,
                account_limit: None,
                current_balance: Some(1000.0),
                debt_owed: 0.0,
                remaining_to_target: 4000.0,
                rough_months: Some(6),
                target_amount: 5000.0,
                monthly_amount: 700.0,
                priority: 1,
                locked: false,
                archived: false,
            }],
            previous_plans: vec![],
            living_off_savings_active: false,
        };

        let normal_tmpl = SavingsPlanTemplate {
            plan: base_plan.clone(),
            accounts: vec![],
            editing: false,
            editing_item: None,
            monthly_pot: None,
        };
        let normal_html = normal_tmpl.render().expect("normal template renders");
        assert!(!normal_html.contains("living-off-savings-paused-banner"));
        assert!(!normal_html.contains("Savings Drawdown"));
        assert!(normal_html.contains("Monthly Income"));

        let mut paused_plan = base_plan;
        paused_plan.incoming_total = 2150.0;
        apply_living_off_savings_to_savings_plan_dto(&mut paused_plan, 800.0);

        let paused_tmpl = SavingsPlanTemplate {
            plan: paused_plan.clone(),
            accounts: vec![],
            editing: false,
            editing_item: None,
            monthly_pot: None,
        };
        let paused_html = paused_tmpl.render().expect("paused template renders");
        assert!(paused_html.contains("id=\"living-off-savings-paused-banner\""));
        assert!(paused_html.contains("Savings Plan Allocations Paused"));
        assert!(paused_html.contains("Savings Drawdown"));
        assert!(paused_html.contains("Emergency Fund"));
        assert!(paused_html.contains("£700"));

        // Serde backward compatibility: missing livingOffSavingsActive defaults to false
        let mut json_val = serde_json::to_value(&paused_plan).unwrap();
        json_val.as_object_mut().unwrap().remove("livingOffSavingsActive");
        let roundtrip: SavingsPlanDto = serde_json::from_value(json_val).unwrap();
        assert!(!roundtrip.living_off_savings_active);
    }
}
