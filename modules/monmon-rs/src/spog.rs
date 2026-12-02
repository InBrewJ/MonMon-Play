use crate::models::Outgoing;
use crate::money::Pence;
use askama::Template;
use chrono::{Datelike, Local};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogSpendingSectionDto {
    pub heading: String,
    pub planned_amount: Pence,
    pub actual_spent: Pence,
    pub remaining: Pence,
    pub account_name: Option<String>,
    #[serde(default)]
    pub is_grouped_sub_pot: bool,
    #[serde(default)]
    pub grouped_categories: Vec<String>,
    #[serde(default)]
    pub breakdown_tooltip: Option<String>,
}

impl SpogSpendingSectionDto {
    pub fn grouped_categories_label(&self) -> String {
        self.grouped_categories.join(", ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogSpendingPlanDto {
    pub name: String,
    pub max_monthly_allowance: Pence,
    pub spent_this_month: Pence,
    pub remaining_allowance: Pence,
    pub sections: Vec<SpogSpendingSectionDto>,
    pub planned_sections_total: Pence,
    pub allowance_comparison: crate::pot::AllowanceComparison,
    pub remaining_essentials: Pence,
    pub adjusted_fun: Pence,
    pub is_deficit: bool,
    pub absolute_deficit: Pence,
    pub fun_left_per_day: Pence,
    pub days_until_next_payday: i32,
    pub actual_monthly_pot_balance: Pence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogSavingsPlanItemDto {
    pub id: i64,
    pub priority: i32,
    pub name: String,
    pub monthly_amount: Pence,
    pub item_type: String,
    pub account_name: Option<String>,
    pub account_type: Option<String>,
    pub destination_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogMetrics {
    pub incoming_total: Pence,
    pub outgoing_total: Pence,
    pub yearly_bills_reserve: Pence,
    pub yearly_bills_reserve_account: Option<String>,
    pub yearly_bills_reserve_tooltip: Option<String>,
    pub yearly_bills_count: usize,
    pub cycle_yearly_bills_coverage: crate::models::CycleYearlyBillsCoverage,
    pub surplus: Pence,
    pub baseline: Pence,
    pub bills_only_baseline: Pence,
    pub savings_plan_total: Pence,
    pub savings_plan_items: Vec<SpogSavingsPlanItemDto>,
    pub next_pay_day: i32,
    pub next_pay_date: String,
    pub days_between_paydays: i32,
    pub max_per_day: Pence,
    pub max_per_week: Pence,
    pub max_per_month: Pence,
    pub completed_outgoings: Pence,
    pub pending_outgoings: Pence,
    pub bills_cost: Pence,
    pub rent_cost: Pence,
    pub monthly_pot_left_per_day: Pence,
    pub baseline_diff_total: Pence,
    pub is_behind_baseline: bool,
    pub absolute_baseline_diff_total: Pence,
    pub total_available_debit: Pence,
    pub total_available_credit: Pence,
    pub credit_balance: Pence,
    pub credit_limit: Pence,
    pub credit_usage: Pence,
    pub liquid_savings_pot: Pence,
    pub total_savings_pot: Pence,
    pub account_groups: Vec<SpogAccountGroupDto>,
    pub spending_plan: Option<SpogSpendingPlanDto>,
    pub spent_this_month: Pence,
    pub days_until_next_payday: i32,
    pub days_since_last_payday: i32,
    pub is_payday_today: bool,
    pub payday_transfers_count: usize,
    pub payday_transfers_total: Pence,
    #[serde(default)]
    pub living_off_savings_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogAccountStatusDto {
    pub id: i64,
    pub name: String,
    pub nickname: Option<String>,
    pub account_type: String,
    pub latest_balance: Pence,
    pub latest_balance_timestamp: Option<i64>,
    pub time_ago: String,
    pub already_paid: Pence,
    pub pending: Pence,
    pub adjusted_available: Pence,
    pub limit: Pence,
    pub interest_rate: Option<f32>,
    pub freshness_status: String,
    pub freshness_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpogAccountGroupDto {
    pub group_name: String,
    pub icon: String,
    pub accounts: Vec<SpogAccountStatusDto>,
}

pub fn format_time_ago(timestamp_sec: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let ts = if timestamp_sec > 100_000_000_000 {
        timestamp_sec / 1000
    } else {
        timestamp_sec
    };
    let diff = (now - ts).max(0);
    if diff < 60 {
        format!("{}s ago", diff)
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 604800 {
        format!("{}d ago", diff / 86400)
    } else {
        format!("{}w ago", diff / 604800)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendingPaceMetrics {
    pub spent_this_month: Pence,
    pub actual_daily_spend: Pence,
    pub daily_overspend: Pence,
    pub is_overspent_daily: bool,
    pub absolute_daily_overspend: Pence,
    pub baseline_diff_total: Pence,
    pub is_behind_baseline: bool,
    pub absolute_baseline_diff_total: Pence,
    pub days_since_last_payday: i32,
}

pub async fn resolve_user_id(pool: &PgPool, user_id_or_name: &str) -> String {
    let clean = user_id_or_name.trim();
    if clean.is_empty() {
        return "2ccc203f-a98c-488f-a5ba-8d20a384a9fc".to_string();
    }

    // Check user_access table first (canonical MonMon user mapping)
    let row = sqlx::query(
        r#"
        SELECT userid FROM user_access 
        WHERE userid = $1 
           OR (LOWER(username) = LOWER($1) AND userid != username) 
           OR (LOWER(email) = LOWER($1) AND userid != email)
        ORDER BY 
            CASE 
                WHEN length(userid) >= 32 AND userid = $1 THEN 1
                WHEN length(userid) >= 32 AND (LOWER(username) = LOWER($1) OR LOWER(email) = LOWER($1)) THEN 2
                WHEN userid = $1 THEN 3
                ELSE 4
            END, 
            id ASC 
        LIMIT 1
        "#,
    )
    .bind(clean)
    .fetch_optional(pool)
    .await
    .unwrap_or(None);

    if let Some(r) = row {
        return r.get("userid");
    }

    // Check app_user table as fallback if present
    if let Ok(Some(row)) = sqlx::query(
        "SELECT id FROM app_user WHERE LOWER(username) = LOWER($1) OR LOWER(email) = LOWER($1) OR id = $1 LIMIT 1",
    )
    .bind(clean)
    .fetch_optional(pool)
    .await
    {
        return row.get::<String, _>("id");
    }

    clean.to_string()
}

/// Resolves the active monthly pot ID as of a time-travel cutoff from `resolve_cycle_pot_intervals`.
pub fn resolve_as_of_active_pot_id(
    cycle_intervals: &[crate::historic_spent::ActivePotInterval],
) -> Option<i64> {
    cycle_intervals
        .last()
        .filter(|i| !i.pot.archived)
        .map(|i| i.pot.id)
}

/// Computes SPOG's "Spent This Month" using the exact same synthesized pot spend engine
/// as `/historicSpent#pots` (final pot's accounts scanned full-cycle + earlier-only pot
/// accounts scanned within their active windows), guaranteeing penny-exact parity.
pub fn compute_spog_spent_this_month(
    monthly_pots: &[crate::historic_spent::PotRecord],
    balance_map: &std::collections::HashMap<i64, Vec<(i64, f32)>>,
    cycle_start_sec: i64,
    cycle_end_sec: i64,
    now_sec: i64,
    as_of_epoch_end: Option<i64>,
) -> Pence {
    let cycle_intervals = crate::historic_spent::resolve_cycle_pot_intervals(
        monthly_pots,
        cycle_start_sec,
        cycle_end_sec,
        true,
        as_of_epoch_end,
    );
    let empty_names = std::collections::HashMap::new();
    let (spent_this_month, _, _) = crate::historic_spent::compute_cycle_synthesized_pot_spend(
        &cycle_intervals,
        balance_map,
        &empty_names,
        cycle_start_sec,
        cycle_end_sec,
        now_sec,
        true,
    );
    spent_this_month.max(Pence::ZERO)
}

fn parse_pot_section_defs(
    sp_sections_json: Option<&str>,
    sp_food: Option<f32>,
    sp_fuel: Option<f32>,
    sp_trans: Option<f32>,
    food_account_id: Option<i64>,
    fuel_account_id: Option<i64>,
    transport_account_id: Option<i64>,
) -> Vec<(String, Pence, Option<i64>)> {
    let mut section_defs = crate::pot::parse_sections_json(sp_sections_json);
    if section_defs.is_empty() {
        if let Some(f) = sp_food {
            if f.is_finite() && f > 0.0 {
                section_defs.push(("Food".to_string(), Pence::from_pounds_f32(f), food_account_id));
            }
        }
        if let Some(f) = sp_fuel {
            if f.is_finite() && f > 0.0 {
                section_defs.push(("Fuel".to_string(), Pence::from_pounds_f32(f), fuel_account_id));
            }
        }
        if let Some(t) = sp_trans {
            if t.is_finite() && t > 0.0 {
                section_defs.push((
                    "Transport".to_string(),
                    Pence::from_pounds_f32(t),
                    transport_account_id,
                ));
            }
        }
    }
    section_defs
}

#[allow(clippy::too_many_arguments)]
fn build_spog_spending_sections_from_defs(
    section_defs: &[(String, Pence, Option<i64>)],
    all_account_statuses: &[SpogAccountStatusDto],
    balance_map: &std::collections::HashMap<i64, Vec<(i64, f32)>>,
    cycle_start_sec: i64,
    now_sec: i64,
    days_left: i32,
    days_between_paydays: i32,
) -> Vec<SpogSpendingSectionDto> {
    let fraction = (days_left as f64 / days_between_paydays.max(1) as f64).clamp(0.0, 1.0);

    // Count how many spending plan categories share each linked account.
    let mut account_counts: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for (_, _, account_id) in section_defs {
        if let Some(aid) = account_id {
            *account_counts.entry(*aid).or_insert(0) += 1;
        }
    }

    let mut emitted_grouped_accounts: std::collections::HashSet<i64> =
        std::collections::HashSet::new();
    let mut result = Vec::new();

    for (idx, (heading, amount, account_id)) in section_defs.iter().enumerate() {
        if let Some(aid) = *account_id {
            if account_counts.get(&aid).copied().unwrap_or(0) > 1 {
                if !emitted_grouped_accounts.insert(aid) {
                    continue;
                }

                let mut combined_planned = Pence::ZERO;
                let mut categories = Vec::new();
                let mut tooltip_parts = Vec::new();
                for (h, amt, other_aid) in &section_defs[idx..] {
                    if *other_aid == Some(aid) {
                        combined_planned += *amt;
                        categories.push(h.clone());
                        tooltip_parts.push(format!("{}: £{}", h, amt));
                    }
                }

                let acc_name = resolve_spending_section_account_name(all_account_statuses, aid);
                let display_name = acc_name
                    .clone()
                    .unwrap_or_else(|| format!("Account #{}", aid));
                let spent = balance_map
                    .get(&aid)
                    .map(|b| {
                        crate::historic_spent::calculate_account_spent(b, cycle_start_sec, now_sec)
                    })
                    .unwrap_or(0.0);
                let spent_p = Pence::from_pounds_f32(spent);
                let rem = (combined_planned - spent_p).max(Pence::ZERO);

                result.push(SpogSpendingSectionDto {
                    heading: display_name,
                    planned_amount: combined_planned,
                    actual_spent: spent_p,
                    remaining: rem,
                    account_name: acc_name,
                    is_grouped_sub_pot: true,
                    grouped_categories: categories,
                    breakdown_tooltip: Some(tooltip_parts.join(", ")),
                });
                continue;
            }

            let acc_name = resolve_spending_section_account_name(all_account_statuses, aid);
            let spent = balance_map
                .get(&aid)
                .map(|b| {
                    crate::historic_spent::calculate_account_spent(b, cycle_start_sec, now_sec)
                })
                .unwrap_or(0.0);
            let spent_p = Pence::from_pounds_f32(spent);
            let rem = (*amount - spent_p).max(Pence::ZERO);

            result.push(SpogSpendingSectionDto {
                heading: heading.clone(),
                planned_amount: *amount,
                actual_spent: spent_p,
                remaining: rem,
                account_name: acc_name,
                is_grouped_sub_pot: false,
                grouped_categories: Vec::new(),
                breakdown_tooltip: None,
            });
        } else {
            let rem = *amount * fraction;
            result.push(SpogSpendingSectionDto {
                heading: heading.clone(),
                planned_amount: *amount,
                actual_spent: Pence::ZERO,
                remaining: rem,
                account_name: None,
                is_grouped_sub_pot: false,
                grouped_categories: Vec::new(),
                breakdown_tooltip: None,
            });
        }
    }

    result
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
fn build_spog_spending_sections(
    sp_sections_json: Option<&str>,
    sp_food: Option<f32>,
    sp_fuel: Option<f32>,
    sp_trans: Option<f32>,
    food_account_id: Option<i64>,
    fuel_account_id: Option<i64>,
    transport_account_id: Option<i64>,
    all_account_statuses: &[SpogAccountStatusDto],
    balance_map: &std::collections::HashMap<i64, Vec<(i64, f32)>>,
    cycle_start_sec: i64,
    now_sec: i64,
    days_left: i32,
    days_between_paydays: i32,
) -> Vec<SpogSpendingSectionDto> {
    let section_defs = parse_pot_section_defs(
        sp_sections_json,
        sp_food,
        sp_fuel,
        sp_trans,
        food_account_id,
        fuel_account_id,
        transport_account_id,
    );
    build_spog_spending_sections_from_defs(
        &section_defs,
        all_account_statuses,
        balance_map,
        cycle_start_sec,
        now_sec,
        days_left,
        days_between_paydays,
    )
}

/// Assembles `SpogSpendingPlanDto` from category `(heading, amount, account_id)` definitions.
#[allow(clippy::too_many_arguments)]
fn assemble_spog_spending_plan(
    name: String,
    section_defs: &[(String, Pence, Option<i64>)],
    all_account_statuses: &[SpogAccountStatusDto],
    balance_map: &std::collections::HashMap<i64, Vec<(i64, f32)>>,
    cycle_start_sec: i64,
    now_sec: i64,
    days_left: i32,
    days_between_paydays: i32,
    surplus: Pence,
    spent_this_month: Pence,
    pot_balance: Pence,
) -> SpogSpendingPlanDto {
    let sections = build_spog_spending_sections_from_defs(
        section_defs,
        all_account_statuses,
        balance_map,
        cycle_start_sec,
        now_sec,
        days_left,
        days_between_paydays,
    );

    let planned_sections_total: Pence = sections.iter().map(|s| s.planned_amount).sum();
    let allowance_comparison =
        crate::pot::compare_to_allowance(planned_sections_total, surplus);
    let remaining_essentials: Pence = sections.iter().map(|s| s.remaining).sum();
    let remaining_allowance = (surplus - spent_this_month).max(Pence::ZERO);
    let adjusted_fun = remaining_allowance - remaining_essentials;
    let is_deficit = adjusted_fun.is_negative();
    let absolute_deficit = adjusted_fun.abs();
    let fun_left_per_day = if is_deficit || days_left <= 0 {
        Pence::ZERO
    } else {
        adjusted_fun.checked_div_days(days_left as i64)
    };

    SpogSpendingPlanDto {
        name,
        max_monthly_allowance: surplus,
        spent_this_month,
        remaining_allowance,
        sections,
        planned_sections_total,
        allowance_comparison,
        remaining_essentials,
        adjusted_fun,
        is_deficit,
        absolute_deficit,
        fun_left_per_day,
        days_until_next_payday: days_left,
        actual_monthly_pot_balance: pot_balance,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleOutgoingsSummary {
    /// Recurring monthly outgoings deducted from monthly salary budget (excludes yearly bills,
    /// which are evaluated against their outgoing accounts via `CycleYearlyBillsCoverage`).
    pub outgoing_total: Pence,
    /// Total cost of yearly bills due in this pay cycle (informational / reflected in Pending).
    pub cycle_yearly_total: Pence,
    pub bills_cost: Pence,
    pub rent_cost: Pence,
    pub completed_outgoings: Pence,
    pub pending_outgoings: Pence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountCycleOutgoings {
    pub already_paid: Pence,
    pub pending: Pence,
    pub latest_due_day: Option<i32>,
    pub latest_due_date: Option<chrono::NaiveDate>,
    pub latest_outgoing_name: Option<String>,
}

pub fn compute_cycle_outgoings_summary(
    user_outgoings: &[Outgoing],
    today: chrono::NaiveDate,
    nominal_payday: i32,
) -> CycleOutgoingsSummary {
    let mut outgoing_total = Pence::ZERO;
    let mut cycle_yearly_total = Pence::ZERO;
    let mut bills_cost = Pence::ZERO;
    let mut rent_cost = Pence::ZERO;
    let mut completed_outgoings = Pence::ZERO;
    let mut pending_outgoings = Pence::ZERO;

    for o in user_outgoings {
        if o.hidden_from_total.unwrap_or(false)
            || o.paused.unwrap_or(false)
            || o.archived.unwrap_or(false)
        {
            continue;
        }
        let Some(due_date) = crate::anchoring::resolve_outgoing_date_in_cycle(
            o.outgoing_day,
            o.outgoing_month,
            o.year_interval,
            o.starting_year,
            today,
            nominal_payday,
        ) else {
            continue;
        };

        let cost = Pence::from_pounds_f32(o.cost);
        if o.is_yearly() {
            cycle_yearly_total += cost;
        } else {
            outgoing_total += cost;
            if o.bill.unwrap_or(false) {
                bills_cost += cost;
            }
            if o.rent.unwrap_or(false) {
                rent_cost += cost;
            }
        }
        if due_date <= today {
            completed_outgoings += cost;
        } else {
            pending_outgoings += cost;
        }
    }

    CycleOutgoingsSummary {
        outgoing_total,
        cycle_yearly_total,
        bills_cost,
        rent_cost,
        completed_outgoings,
        pending_outgoings,
    }
}

pub fn compute_account_cycle_outgoings(
    user_outgoings: &[Outgoing],
    account_id: i64,
    today: chrono::NaiveDate,
    nominal_payday: i32,
) -> AccountCycleOutgoings {
    let mut already_paid = Pence::ZERO;
    let mut pending = Pence::ZERO;
    let mut latest_due_day: Option<i32> = None;
    let mut latest_due_date: Option<chrono::NaiveDate> = None;
    let mut latest_outgoing_name: Option<String> = None;

    for o in user_outgoings {
        if o.account_id != Some(account_id) {
            continue;
        }
        if o.hidden_from_total.unwrap_or(false)
            || o.paused.unwrap_or(false)
            || o.archived.unwrap_or(false)
        {
            continue;
        }
        let Some(due_date) = crate::anchoring::resolve_outgoing_date_in_cycle(
            o.outgoing_day,
            o.outgoing_month,
            o.year_interval,
            o.starting_year,
            today,
            nominal_payday,
        ) else {
            continue;
        };

        let cost = Pence::from_pounds_f32(o.cost);
        if due_date <= today {
            already_paid += cost;
            if latest_due_date.map_or(true, |d| due_date >= d) {
                latest_due_day = Some(due_date.day() as i32);
                latest_due_date = Some(due_date);
                latest_outgoing_name = Some(o.name.clone());
            }
        } else {
            pending += cost;
        }
    }

    AccountCycleOutgoings {
        already_paid,
        pending,
        latest_due_day,
        latest_due_date,
        latest_outgoing_name,
    }
}

pub fn compute_spog_surplus_and_baselines(
    incoming_total: Pence,
    outgoing_total: Pence,
    bills_cost: Pence,
    yearly_bills_reserve: Pence,
    savings_plan_cost: Pence,
) -> (Pence, Pence, Pence) {
    let surplus =
        (incoming_total - outgoing_total - yearly_bills_reserve - savings_plan_cost).max(Pence::ZERO);
    let baseline = surplus + outgoing_total + yearly_bills_reserve;
    let bills_only_baseline = surplus + bills_cost + yearly_bills_reserve;
    (surplus, baseline, bills_only_baseline)
}

pub async fn calculate_spog(pool: &PgPool, raw_user_id: &str) -> Result<SpogMetrics, sqlx::Error> {
    calculate_spog_as_of(pool, raw_user_id, None).await
}

fn resolve_spending_section_account_name(
    all_account_statuses: &[SpogAccountStatusDto],
    account_id: i64,
) -> Option<String> {
    all_account_statuses
        .iter()
        .find(|a| a.id == account_id)
        .map(|a| a.name.trim().to_string())
        .filter(|name| !name.is_empty())
}

pub async fn calculate_spog_as_of(
    pool: &PgPool,
    raw_user_id: &str,
    as_of: Option<chrono::NaiveDate>,
) -> Result<SpogMetrics, sqlx::Error> {
    let user_id = resolve_user_id(pool, raw_user_id).await;

    // 1. Calendar logic
    let today = as_of.unwrap_or_else(|| Local::now().date_naive());
    let as_of_epoch_end = as_of.map(|d| d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp());

    // 2. Incomings (or Living off Savings Drawdown when active and not time-traveling)
    let income_ctx = crate::savings_only::resolve_effective_income_context(pool, &user_id, as_of).await?;
    let living_off_savings_active = income_ctx.is_living_off_savings;
    let incoming_total = income_ctx.incoming_total;
    let next_pay_day: i32 = income_ctx.nominal_payday;

    let nominal_payday = next_pay_day.max(1);
    let cycle_start = crate::historic_spent::find_last_payday_date(today, nominal_payday);
    let cycle_end = crate::historic_spent::find_next_payday_date(today, nominal_payday);
    let days_between_paydays = (cycle_end - cycle_start).num_days().max(1) as i32;
    let days_since_last_payday = ((today - cycle_start).num_days() as i32)
        .min(days_between_paydays)
        .max(1);
    let days_until_next_payday = (cycle_end - today).num_days().max(1) as i32;
    let days_left = days_until_next_payday;

    // 3. Outgoings with Rent & Bill Breakdown (pay-cycle anchored dates so payday marks cycle bills as Pending)
    let user_outgoings = crate::db::list_outgoings_as_of(pool, &user_id, as_of).await.unwrap_or_default();
    let cycle_outgoings = compute_cycle_outgoings_summary(&user_outgoings, today, nominal_payday);
    let outgoing_total = cycle_outgoings.outgoing_total;
    let bills_cost = cycle_outgoings.bills_cost;
    let rent_cost = cycle_outgoings.rent_cost;
    let completed_outgoings = cycle_outgoings.completed_outgoings;
    let pending_outgoings = cycle_outgoings.pending_outgoings;

    // Check cycle-due yearly bills against their assigned outgoing account balances (alert on shortfall,
    // never auto-deduct from monthly salary / Living Allowance)
    let cycle_yearly_bills_coverage = crate::db::load_cycle_yearly_bills_coverage(
        pool,
        &user_outgoings,
        today,
        nominal_payday,
        as_of_epoch_end,
    )
    .await;

    // Yearly Bills Reserve (MonMon Calculated sinking fund — kept separate from direct outgoings/pending,
    // deducted from surplus so SPOG MAX/day stays 1:1 aligned with Savings Plan Breadline)
    let yearly_reserve_info = crate::db::load_user_yearly_bills_reserve(
        pool,
        &user_id,
        today,
        nominal_payday,
        &user_outgoings,
        as_of_epoch_end,
    )
    .await;
    let (
        yearly_bills_reserve,
        yearly_bills_reserve_account,
        yearly_bills_reserve_tooltip,
        yearly_bills_count,
    ) = match yearly_reserve_info {
        Some(info) if info.calc.monthly_saving >= 0.005 => (
            Pence::from_pounds_f32(info.calc.monthly_saving),
            info.account_name,
            Some(info.calc.format_tooltip()),
            info.calc.upcoming_count,
        ),
        _ => (Pence::ZERO, None, None, 0),
    };

    // Surplus & Allowances (accounting for active Savings Plan percentage & Yearly Bills Reserve;
    // Living off Savings pauses Savings Plan transfers at £0 without mutating DB rows)
    let (active_plan_id, savings_percentage) = if living_off_savings_active {
        (None, 0)
    } else {
        let savings_plan_row = sqlx::query(
            r#"
            SELECT id, savingspercentage
            FROM savings_plan
            WHERE (userid = $1 OR user_id = $1)
              AND (archived IS NULL OR archived = false)
            ORDER BY createdat DESC NULLS LAST, id DESC
            LIMIT 1
            "#,
        )
        .bind(&user_id)
        .fetch_optional(pool)
        .await?;

        match savings_plan_row {
            Some(r) => (Some(r.get::<i64, _>("id")), r.get::<i32, _>("savingspercentage")),
            None => (None, 0),
        }
    };
    let savings_plan_cost = if living_off_savings_active {
        Pence::ZERO
    } else {
        incoming_total * (savings_percentage as f64 / 100.0)
    };
    let (surplus, baseline, bills_only_baseline) = compute_spog_surplus_and_baselines(
        incoming_total,
        outgoing_total,
        bills_cost,
        yearly_bills_reserve,
        savings_plan_cost,
    );
    let max_per_day = surplus.checked_div_days(days_between_paydays as i64);
    let max_per_week = max_per_day * 7i64;
    let max_per_month = surplus;

    // Fetch active Savings Plan priority items for Payday transfers overview (empty when paused)
    let mut savings_plan_items = Vec::new();
    if let Some(pid) = active_plan_id {
        let items_rows = sqlx::query(
            r#"
            SELECT
                i.id, i.name, COALESCE(i.monthlyamount, 0.0)::real AS monthlyamount,
                COALESCE(i.priority, 1) AS priority,
                COALESCE(i.type, 'SAVINGS_TARGET') AS item_type,
                a.name AS account_name,
                a.type AS account_type
            FROM savings_plan_item i
            LEFT JOIN account a ON a.id = i.account_id
            WHERE i.savings_plan_id = $1
              AND (i.archived IS NULL OR i.archived = false)
            ORDER BY i.priority ASC NULLS LAST, i.id ASC
            "#,
        )
        .bind(pid)
        .fetch_all(pool)
        .await
        .unwrap_or_default();

        for r in items_rows {
            let item_type: String = r.get("item_type");
            let acc_name: Option<String> = r.get("account_name");
            let acc_type: Option<String> = r.get("account_type");
            let monthly_amt_f: f32 = r.get("monthlyamount");
            let monthly_amount = Pence::from_pounds_f32(monthly_amt_f);

            let dest_label = if let Some(ref aname) = acc_name {
                let type_desc = match acc_type.as_deref().unwrap_or("").to_uppercase().as_str() {
                    "CREDIT" => "Credit Card",
                    "SHORT_TERM_SAVINGS" | "SAVINGS" => "Savings Account",
                    "LONG_TERM_SAVINGS" => "Long-term Savings / ISA",
                    "DEBIT" | "CURRENT" => "Debit Account",
                    "DEBIT_SHARED_BILLS" => "Shared Bills Account",
                    "LOAN" => "Loan",
                    "MORTGAGE" => "Mortgage",
                    "PENSION" => "Pension",
                    "INVESTMENT" => "Investment",
                    _ => "Account",
                };
                format!("{} ({})", aname, type_desc)
            } else {
                "No linked account".to_string()
            };

            savings_plan_items.push(SpogSavingsPlanItemDto {
                id: r.get("id"),
                priority: r.get("priority"),
                name: r.get("name"),
                monthly_amount,
                item_type,
                account_name: acc_name,
                account_type: acc_type,
                destination_label: dest_label,
            });
        }
    }

    // 4. Accounts & Balances and Freshness Calculation
    let accounts_rows = match as_of_epoch_end {
        Some(cutoff) => {
            sqlx::query(
                r#"
                SELECT 
                    id, name, nickname, type,
                    COALESCE(account_limit, 0.0)::real AS limit_val,
                    interest_rate
                FROM account
                WHERE (userid = $1 OR user_id = $1)
                  AND (created_at IS NULL OR (CASE WHEN created_at > 100000000000 THEN created_at/1000 ELSE created_at END) <= $2)
                  AND (archived IS FALSE OR archived_at IS NULL OR (CASE WHEN archived_at > 100000000000 THEN archived_at/1000 ELSE archived_at END) > $2)
                ORDER BY name ASC
                "#,
            )
            .bind(&user_id)
            .bind(cutoff)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query(
                r#"
                SELECT 
                    id, name, nickname, type,
                    COALESCE(account_limit, 0.0)::real AS limit_val,
                    interest_rate
                FROM account
                WHERE (userid = $1 OR user_id = $1)
                  AND (archived IS NULL OR archived = false)
                ORDER BY name ASC
                "#,
            )
            .bind(&user_id)
            .fetch_all(pool)
            .await?
        }
    };

    let mut total_available_debit = Pence::ZERO;
    let mut total_available_credit = Pence::ZERO;
    let mut credit_balance = Pence::ZERO;
    let mut credit_limit = Pence::ZERO;
    let mut liquid_savings_pot = Pence::ZERO;
    let mut total_savings_pot = Pence::ZERO;

    let mut all_account_statuses = Vec::new();

    for row in accounts_rows {
        let acc_id: i64 = row.get("id");
        let name: String = row.get("name");
        let nickname: Option<String> = row.get("nickname");
        let acc_type: String = row.get("type");
        let limit_val = Pence::from_pounds_f32(row.get::<f32, _>("limit_val"));
        let interest_rate: Option<f32> = row.get("interest_rate");

        // Fetch latest balance for this account as of cutoff (if time traveling)
        let bal_row = if let Some(cutoff) = as_of_epoch_end {
            sqlx::query(
                "SELECT COALESCE(value, 0.0)::real AS value, COALESCE(timestamp, 0)::bigint AS timestamp FROM balance WHERE account_id = $1 AND (archived IS NULL OR archived = false) AND (CASE WHEN timestamp > 100000000000 THEN timestamp / 1000 ELSE timestamp END) <= $2 ORDER BY (CASE WHEN timestamp > 100000000000 THEN timestamp / 1000 ELSE timestamp END) DESC, id DESC LIMIT 1",
            )
            .bind(acc_id)
            .bind(cutoff)
            .fetch_optional(pool)
            .await
            .unwrap_or(None)
        } else {
            sqlx::query(
                "SELECT COALESCE(value, 0.0)::real AS value, COALESCE(timestamp, 0)::bigint AS timestamp FROM balance WHERE account_id = $1 AND (archived IS NULL OR archived = false) ORDER BY timestamp DESC, id DESC LIMIT 1",
            )
            .bind(acc_id)
            .fetch_optional(pool)
            .await
            .unwrap_or(None)
        };

        // If time traveling and the account had no balance recorded yet on or before cutoff, skip it
        if as_of_epoch_end.is_some() && bal_row.is_none() {
            continue;
        }

        let (latest_balance, latest_balance_timestamp) = match bal_row {
            Some(r) => {
                let val = Pence::from_pounds_f32(r.get::<f32, _>("value"));
                let ts: i64 = r.get("timestamp");
                let ts_sec = if ts > 100_000_000_000 { ts / 1000 } else { ts };
                (val, Some(ts_sec))
            }
            None => (Pence::ZERO, None),
        };

        // Resolve outgoings for this account in the active pay cycle (same source as Card 1)
        let acc_cycle = compute_account_cycle_outgoings(&user_outgoings, acc_id, today, nominal_payday);
        let already_paid = acc_cycle.already_paid;
        let pending = acc_cycle.pending;
        let latest_due_day = acc_cycle.latest_due_day;
        let latest_due_date = acc_cycle.latest_due_date;
        let latest_outgoing_name = acc_cycle.latest_outgoing_name;

        let adjusted_available = match acc_type.to_uppercase().as_str() {
            "SHORT_TERM_SAVINGS" | "LONG_TERM_SAVINGS" | "SAVINGS" | "PENSION" => latest_balance,
            "LOAN" | "MORTGAGE" => latest_balance,
            _ => latest_balance - pending,
        };

        // Freshness status calculation
        let (freshness_status, freshness_message) = match latest_balance_timestamp {
            None => (
                "NO_BALANCE".to_string(),
                "No balance recorded".to_string(),
            ),
            Some(bal_ts) => {
                if let (Some(due_day), Some(due_date)) = (latest_due_day, latest_due_date) {
                    let due_ts = due_date
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_local_timezone(chrono::Utc)
                        .unwrap()
                        .timestamp();
                    let out_name_str = latest_outgoing_name.unwrap_or_else(|| "payment".to_string());
                    if bal_ts >= due_ts {
                        (
                            "FRESH".to_string(),
                            format!(
                                "Up to date: balance recorded after {} on day {}",
                                out_name_str, due_day
                            ),
                        )
                    } else {
                        (
                            "STALE".to_string(),
                            format!(
                                "Balance Stale: {} was due on day {} after last balance snapshot",
                                out_name_str, due_day
                            ),
                        )
                    }
                } else {
                    (
                        "NO_PAYMENT_DUE".to_string(),
                        "No payments due yet this cycle".to_string(),
                    )
                }
            }
        };

        let time_ago = latest_balance_timestamp
            .map(format_time_ago)
            .unwrap_or_else(|| "never".to_string());

        // Update overall summary metrics
        match acc_type.to_uppercase().as_str() {
            "DEBIT" | "CURRENT" => {
                total_available_debit += adjusted_available;
            }
            "CREDIT" => {
                credit_limit += limit_val;
                let used = (limit_val - latest_balance).max(Pence::ZERO);
                credit_balance += used;
                total_available_credit += adjusted_available;
            }
            "SAVINGS" | "SHORT_TERM_SAVINGS" => {
                liquid_savings_pot += latest_balance;
                total_savings_pot += latest_balance;
            }
            "LONG_TERM_SAVINGS" | "PENSION" => {
                total_savings_pot += latest_balance;
            }
            _ => {
                // LOAN, MORTGAGE, DEBIT_SHARED_BILLS, etc. are NOT added to debit
            }
        }

        all_account_statuses.push(SpogAccountStatusDto {
            id: acc_id,
            name,
            nickname,
            account_type: acc_type,
            latest_balance,
            latest_balance_timestamp,
            time_ago,
            already_paid,
            pending,
            adjusted_available,
            limit: limit_val,
            interest_rate,
            freshness_status,
            freshness_message,
        });
    }

    // Group accounts in specified order:
    // 1. debit (CURRENT, DEBIT)
    // 2. credit (CREDIT)
    // 3. shared debit bills (DEBIT_SHARED_BILLS)
    // 4. savings accounts (SHORT_TERM_SAVINGS, LONG_TERM_SAVINGS, SAVINGS)
    // 5. loans & mortgages (LOAN, MORTGAGE)
    // 6. pensions and investments (PENSION, INVESTMENT)
    let mut account_groups = Vec::new();
    let group_defs: [(&str, &str, &[&str]); 6] = [
        (
            "Debit Accounts",
            "fas fa-university",
            &["CURRENT", "DEBIT"],
        ),
        ("Credit Cards", "fas fa-credit-card", &["CREDIT"]),
        (
            "Shared Debit Bills",
            "fas fa-file-invoice-dollar",
            &["DEBIT_SHARED_BILLS"],
        ),
        (
            "Savings Accounts",
            "fas fa-piggy-bank",
            &["SHORT_TERM_SAVINGS", "LONG_TERM_SAVINGS", "SAVINGS"],
        ),
        (
            "Loans & Mortgages",
            "fas fa-hand-holding-usd",
            &["LOAN", "MORTGAGE"],
        ),
        (
            "Pensions & Investments",
            "fas fa-landmark",
            &["PENSION", "INVESTMENT"],
        ),
    ];

    for (g_name, g_icon, g_types) in group_defs {
        let matching: Vec<SpogAccountStatusDto> = all_account_statuses
            .iter()
            .filter(|a| g_types.contains(&a.account_type.to_uppercase().as_str()))
            .cloned()
            .collect();
        if !matching.is_empty() {
            account_groups.push(SpogAccountGroupDto {
                group_name: g_name.to_string(),
                icon: g_icon.to_string(),
                accounts: matching,
            });
        }
    }

    let other_accounts: Vec<SpogAccountStatusDto> = all_account_statuses
        .iter()
        .filter(|a| {
            !group_defs
                .iter()
                .any(|(_, _, g_types)| g_types.contains(&a.account_type.to_uppercase().as_str()))
        })
        .cloned()
        .collect();
    if !other_accounts.is_empty() {
        account_groups.push(SpogAccountGroupDto {
            group_name: "Other Accounts".to_string(),
            icon: "fas fa-layer-group".to_string(),
            accounts: other_accounts,
        });
    }

    let total_available_credit = total_available_credit.max(Pence::ZERO);
    let credit_balance = credit_balance.max(Pence::ZERO);
    let credit_limit = credit_limit.max(Pence::ZERO);
    let credit_usage = if credit_limit.is_positive() {
        Pence::from_pounds_f64(((credit_balance / credit_limit) * 100.0).clamp(0.0, 100.0))
    } else {
        Pence::ZERO
    };

    // 5. Monthly Pot Left Per Day & Baseline Cash Difference (Card 1)
    let cycle_start_sec = cycle_start
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Utc)
        .unwrap()
        .timestamp();
    let cycle_end_sec = cycle_end
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Utc)
        .unwrap()
        .timestamp();
    let now_sec = as_of_epoch_end.unwrap_or_else(|| chrono::Utc::now().timestamp());

    let monthly_pots = crate::historic_spent::load_user_monthly_pots(pool, &user_id)
        .await
        .unwrap_or_default();
    let cycle_intervals = crate::historic_spent::resolve_cycle_pot_intervals(
        &monthly_pots,
        cycle_start_sec,
        cycle_end_sec,
        true,
        as_of_epoch_end,
    );

    // Card 1 ("Left per day" / pot_balance) stays strictly on the currently active pot's accounts.
    let pot_account_ids: Vec<i64> = if as_of_epoch_end.is_some() {
        cycle_intervals
            .last()
            .filter(|i| !i.pot.archived)
            .map(|i| i.pot.accounts.clone())
            .unwrap_or_default()
    } else {
        let active_pot_id_row = sqlx::query(
            r#"
            SELECT id
            FROM pot
            WHERE (userid = $1 OR user_id = $1)
              AND (archived IS NULL OR archived = false)
              AND type = 'MONTHLY'
            ORDER BY createdat DESC NULLS LAST, id DESC
            LIMIT 1
            "#,
        )
        .bind(&user_id)
        .fetch_optional(pool)
        .await?;

        if let Some(pr) = active_pot_id_row {
            let pot_id: i64 = pr.get("id");
            sqlx::query("SELECT account_id FROM pot_accounts WHERE pot_id = $1")
                .bind(pot_id)
                .fetch_all(pool)
                .await
                .unwrap_or_default()
                .iter()
                .map(|r| r.get::<i64, _>("account_id"))
                .collect()
        } else {
            Vec::new()
        }
    };

    let pot_balance: Pence = all_account_statuses
        .iter()
        .filter(|a| pot_account_ids.contains(&a.id))
        .map(|a| a.adjusted_available)
        .sum();

    let monthly_pot_left_per_day = pot_balance.checked_div_days(days_left.max(1) as i64);

    // Card 1 ("Single Pane of Glass"): Total cash in pot needed to get back to MAX / day baseline
    // Java Spog.java:
    //   monthlyPotTotal = getMonthlyPotLeftPerDay() * daysUntilNextPayday
    //   baselineTotal = maxPerDay * daysUntilNextPayday
    //   baselineDiffTotal = monthlyPotTotal - baselineTotal
    let (baseline_diff_total, is_behind_baseline, absolute_baseline_diff_total) =
        compute_pot_baseline_diff(monthly_pot_left_per_day, max_per_day, days_left);

    // 6. Active Pot Spending Plan & Mini Spending Plan (respecting as_of time-travel cutoff)
    let active_pot_row = if as_of_epoch_end.is_some() {
        if let Some(pid) = resolve_as_of_active_pot_id(&cycle_intervals) {
            sqlx::query(
                r#"
                SELECT p.id, p.spending_plan_name, p.spending_plan_food, p.spending_plan_fuel,
                       p.spending_plan_transport, p.spending_plan_fun, p.spending_plan_sections_json,
                       p.food_account_id, p.fun_account_id, p.fuel_account_id, p.transport_account_id
                FROM pot p
                WHERE p.id = $1
                  AND (p.userid = $2 OR p.user_id = $2)
                LIMIT 1
                "#,
            )
            .bind(pid)
            .bind(&user_id)
            .fetch_optional(pool)
            .await?
        } else {
            None
        }
    } else {
        sqlx::query(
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
        .bind(&user_id)
        .fetch_optional(pool)
        .await?
    };

    let mut balance_acc_ids = pot_account_ids.clone();
    for interval in &cycle_intervals {
        for &aid in &interval.pot.accounts {
            if !balance_acc_ids.contains(&aid) {
                balance_acc_ids.push(aid);
            }
        }
    }
    if let Some(ref pr) = active_pot_row {
        if let Some(ref j) = pr.get::<Option<String>, _>("spending_plan_sections_json") {
            if let Ok(parsed) = serde_json::from_str::<Vec<serde_json::Value>>(j) {
                for s in parsed {
                    if let Some(aid) = s.get("accountId").and_then(|v| v.as_i64()) {
                        if !balance_acc_ids.contains(&aid) {
                            balance_acc_ids.push(aid);
                        }
                    }
                }
            }
        }
        for col in &[
            "food_account_id",
            "fuel_account_id",
            "transport_account_id",
            "fun_account_id",
        ] {
            if let Some(aid) = pr.get::<Option<i64>, _>(*col) {
                if !balance_acc_ids.contains(&aid) {
                    balance_acc_ids.push(aid);
                }
            }
        }
    }

    if living_off_savings_active && income_ctx.settings.plan_key != "active_pot" {
        if let Some(ref sp) = income_ctx.selected_plan {
            for (_, _, acc_id_opt) in &sp.sections {
                if let Some(aid) = acc_id_opt {
                    if !balance_acc_ids.contains(aid) {
                        balance_acc_ids.push(*aid);
                    }
                }
            }
        }
    }

    let balance_map = crate::historic_spent::load_account_balances(pool, &balance_acc_ids)
        .await
        .unwrap_or_default();

    let spent_this_month = compute_spog_spent_this_month(
        &monthly_pots,
        &balance_map,
        cycle_start_sec,
        cycle_end_sec,
        now_sec,
        as_of_epoch_end,
    );

    let spending_plan = if living_off_savings_active && income_ctx.settings.plan_key != "active_pot" {
        income_ctx.selected_plan.as_ref().map(|sp| {
            assemble_spog_spending_plan(
                sp.name.clone(),
                &sp.sections,
                &all_account_statuses,
                &balance_map,
                cycle_start_sec,
                now_sec,
                days_left,
                days_between_paydays,
                surplus,
                spent_this_month,
                pot_balance,
            )
        })
    } else if let Some(ref pr) = active_pot_row {
        let sp_name: Option<String> = pr.get("spending_plan_name");
        if let Some(name) = sp_name {
            if !name.trim().is_empty() {
                let sp_food: Option<f32> = pr.get("spending_plan_food");
                let sp_fuel: Option<f32> = pr.get("spending_plan_fuel");
                let sp_trans: Option<f32> = pr.get("spending_plan_transport");
                let sp_sections_json: Option<String> = pr.get("spending_plan_sections_json");
                let food_account_id: Option<i64> = pr.get("food_account_id");
                let fuel_account_id: Option<i64> = pr.get("fuel_account_id");
                let transport_account_id: Option<i64> = pr.get("transport_account_id");

                let section_defs = parse_pot_section_defs(
                    sp_sections_json.as_deref(),
                    sp_food,
                    sp_fuel,
                    sp_trans,
                    food_account_id,
                    fuel_account_id,
                    transport_account_id,
                );

                Some(assemble_spog_spending_plan(
                    name,
                    &section_defs,
                    &all_account_statuses,
                    &balance_map,
                    cycle_start_sec,
                    now_sec,
                    days_left,
                    days_between_paydays,
                    surplus,
                    spent_this_month,
                    pot_balance,
                ))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let is_payday_today = today == cycle_start || today == cycle_end;

    let mut payday_transfers_count = savings_plan_items.len();
    let mut payday_transfers_total: Pence = savings_plan_items.iter().map(|i| i.monthly_amount).sum();

    if yearly_bills_reserve.is_positive() {
        payday_transfers_count += 1;
        payday_transfers_total += yearly_bills_reserve;
    }

    Ok(SpogMetrics {
        incoming_total,
        outgoing_total,
        yearly_bills_reserve,
        yearly_bills_reserve_account,
        yearly_bills_reserve_tooltip,
        yearly_bills_count,
        cycle_yearly_bills_coverage,
        surplus,
        baseline,
        bills_only_baseline,
        savings_plan_total: savings_plan_cost,
        savings_plan_items,
        next_pay_day,
        next_pay_date: cycle_end.format("%Y-%m-%d").to_string(),
        days_between_paydays,
        max_per_day,
        max_per_week,
        max_per_month,
        completed_outgoings,
        pending_outgoings,
        bills_cost,
        rent_cost,
        monthly_pot_left_per_day,
        baseline_diff_total,
        is_behind_baseline,
        absolute_baseline_diff_total,
        total_available_debit,
        total_available_credit,
        credit_balance,
        credit_limit,
        credit_usage,
        liquid_savings_pot,
        total_savings_pot,
        account_groups,
        spending_plan,
        spent_this_month,
        days_until_next_payday,
        days_since_last_payday,
        is_payday_today,
        payday_transfers_count,
        payday_transfers_total,
        living_off_savings_active,
    })
}

/// Computes the Card 1 ("Single Pane of Glass") total cash needed in the monthly pot
/// to get back to MAX / day baseline:
/// `(monthly_pot_left_per_day * days_until_next_payday) - (max_per_day * days_until_next_payday)`
pub fn compute_pot_baseline_diff(
    monthly_pot_left_per_day: Pence,
    max_per_day: Pence,
    days_until_next_payday: i32,
) -> (Pence, bool, Pence) {
    let days = days_until_next_payday.max(1) as i64;
    let monthly_pot_total = monthly_pot_left_per_day * days;
    let baseline_total = max_per_day * days;
    let diff = monthly_pot_total - baseline_total;
    let is_behind = diff.is_negative();
    (diff, is_behind, diff.abs())
}

/// Computes the Card 2 ("Spent This Month") daily overspend vs MAX / day:
/// `actual_daily_spend - max_per_day`
pub fn compute_daily_overspend(
    actual_daily_spend: Pence,
    max_per_day: Pence,
) -> (Pence, bool, Pence) {
    let daily_overspend = actual_daily_spend - max_per_day;
    let is_overspent = daily_overspend.is_positive();
    (daily_overspend, is_overspent, daily_overspend.abs())
}

pub async fn calculate_spending_pace(
    pool: &PgPool,
    raw_user_id: &str,
) -> Result<SpendingPaceMetrics, sqlx::Error> {
    calculate_spending_pace_as_of(pool, raw_user_id, None).await
}

pub async fn calculate_spending_pace_as_of(
    pool: &PgPool,
    raw_user_id: &str,
    as_of: Option<chrono::NaiveDate>,
) -> Result<SpendingPaceMetrics, sqlx::Error> {
    let user_id = resolve_user_id(pool, raw_user_id).await;
    let spog = calculate_spog_as_of(pool, &user_id, as_of).await?;
    let today = as_of.unwrap_or_else(|| Local::now().date_naive());
    let nominal_payday = spog.next_pay_day.max(1);
    let cycle_start = crate::historic_spent::find_last_payday_date(today, nominal_payday);
    let cycle_end = crate::historic_spent::find_next_payday_date(today, nominal_payday);
    let days_in_cycle = (cycle_end - cycle_start).num_days().max(1) as i32;
    let days_elapsed = ((today - cycle_start).num_days() as i32)
        .min(days_in_cycle)
        .max(1);

    let spent_this_month = spog.spent_this_month;
    let actual_daily_spend = spent_this_month.checked_div_days(days_elapsed as i64);

    let (daily_overspend, is_overspent_daily, absolute_daily_overspend) =
        compute_daily_overspend(actual_daily_spend, spog.max_per_day);

    Ok(SpendingPaceMetrics {
        spent_this_month,
        actual_daily_spend,
        daily_overspend,
        is_overspent_daily,
        absolute_daily_overspend,
        baseline_diff_total: spog.baseline_diff_total,
        is_behind_baseline: spog.is_behind_baseline,
        absolute_baseline_diff_total: spog.absolute_baseline_diff_total,
        days_since_last_payday: days_elapsed,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpendingPaceChunkDto {
    pub chunk_index: i32,
    pub label: String,
    pub date_range: String,
    pub date_range_str: String,
    pub start_date: String,
    pub end_date: String,
    pub start_day: i32,
    pub end_day: i32,
    pub days_in_chunk: i32,
    pub days_elapsed: i32,
    pub total_spent: Pence,
    pub spending_pace: Pence,
    pub pace: Pence,
    pub cumulative_spent: Pence,
    pub cumulative_days_elapsed: i32,
    pub cumulative_pace: Pence,
    pub target_max_pace: Pence,
    pub difference_from_max: Pence,
    pub is_current: bool,
    pub is_future: bool,
    pub is_over_target: bool,
    pub is_over_budget: bool,
}

#[derive(askama::Template)]
#[template(path = "spending_pace.html")]
pub struct SpendingPaceTemplate {
    pub days_elapsed: i32,
    pub days_in_cycle: i32,
    pub max_per_day: Pence,
    pub monthly_budget: Pence,
    pub actual_daily_spend: Pence,
    pub spent_this_month: Pence,
    pub absolute_baseline_diff_total: Pence,
    pub is_behind_baseline: bool,
    pub chunks: Vec<SpendingPaceChunkDto>,
    pub chart_json: String,
    #[allow(dead_code)]
    pub cycle_offset: i32,
    pub available_cycles_count: usize,
    pub is_current_cycle: bool,
    pub cycle_date_range: String,
    pub has_prev_cycle: bool,
    pub has_next_cycle: bool,
    pub prev_cycle_offset: i32,
    pub next_cycle_offset: i32,
}

pub async fn get_spending_pace_page(
    state: &std::sync::Arc<crate::AppState>,
    raw_user_id: &str,
    cycle_offset: i32,
    as_of: Option<chrono::NaiveDate>,
) -> Result<axum::response::Html<String>, (axum::http::StatusCode, String)> {
    let user_id = resolve_user_id(&state.pool, raw_user_id).await;
    let available_cycles =
        crate::historic_spent::calculate_historic_cycles(&state.pool, &user_id, 12, as_of)
            .await
            .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let today = as_of.unwrap_or_else(|| Local::now().date_naive());
    let as_of_epoch_end =
        as_of.map(|d| d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp());
    let available_cycles_count = available_cycles.len();
    let safe_offset = (cycle_offset.max(0) as usize).min(available_cycles_count.saturating_sub(1));

    let selected = if !available_cycles.is_empty() {
        &available_cycles[safe_offset]
    } else {
        return Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "No cycles available".to_string(),
        ));
    };

    let cycle_start_date = selected.cycle_start_date;
    let _cycle_end_date = selected.cycle_end_date;
    let is_current_cycle = selected.is_current_cycle;
    let days_in_cycle = selected.days_in_cycle.max(1);
    let days_elapsed = selected.days_elapsed;
    let monthly_budget = Pence::from_pounds_f32(selected.pot_allowance);
    let max_per_day = monthly_budget.checked_div_days(days_in_cycle as i64);
    let cycle_date_range = selected.cycle_date_range.clone();
    let pot_account_ids = selected.pot_account_ids.clone();

    // Load balances and ledger modes for pot accounts
    let balance_map = crate::historic_spent::load_account_balances(&state.pool, &pot_account_ids)
        .await
        .unwrap_or_default();

    let account_rows = sqlx::query(
        "SELECT id, COALESCE(ledger_mode, 'ABL') AS ledger_mode, type FROM account WHERE id = ANY($1)",
    )
    .bind(&pot_account_ids)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let mut account_ledger_modes: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    for r in account_rows {
        let aid: i64 = r.get("id");
        let lm: String = r.get("ledger_mode");
        let atype: String = r.get("type");
        if atype.to_uppercase() != "PENSION" && atype.to_uppercase() != "LOAN" {
            account_ledger_modes.insert(aid, lm);
        }
    }

    // Build 5-day chunks
    let mut chunks = Vec::new();
    let mut cumulative_spent = Pence::ZERO;
    let mut cumulative_days_elapsed = 0i32;

    let mut start_day = 1;
    let mut chunk_index = 1;

    while start_day <= days_in_cycle {
        let end_day = (start_day + 4).min(days_in_cycle);
        let days_in_chunk = end_day - start_day + 1;
        let chunk_start_date = cycle_start_date + chrono::Duration::days((start_day - 1) as i64);
        let chunk_end_date = cycle_start_date + chrono::Duration::days((end_day - 1) as i64);

        let chunk_start_sec = chunk_start_date
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Utc)
            .unwrap()
            .timestamp();
        let chunk_end_sec = chunk_end_date
            .and_hms_opt(23, 59, 59)
            .unwrap()
            .and_local_timezone(chrono::Utc)
            .unwrap()
            .timestamp();

        let (is_current, is_future, chunk_days_elapsed) = if is_current_cycle {
            if today < chunk_start_date {
                (false, true, 0)
            } else if today > chunk_end_date {
                (false, false, days_in_chunk)
            } else {
                let elapsed = ((today - chunk_start_date).num_days() as i32 + 1).min(days_in_chunk);
                (true, false, elapsed)
            }
        } else {
            (false, false, days_in_chunk)
        };

        let chunk_spent = if !is_future {
            let effective_end_sec = if is_current {
                as_of_epoch_end.unwrap_or_else(|| chrono::Utc::now().timestamp())
            } else {
                chunk_end_sec
            };

            let tbl_map = crate::historic_spent::get_accounts_spent_sum_map(
                &state.pool,
                &user_id,
                chunk_start_sec,
                effective_end_sec,
            )
            .await;

            let mut s = 0.0f32;
            for pid in &pot_account_ids {
                let is_tbl = account_ledger_modes.get(pid).map(|m| m == "TBL").unwrap_or(false);
                if is_tbl && tbl_map.contains_key(pid) {
                    s += tbl_map[pid];
                } else if let Some(bals) = balance_map.get(pid) {
                    s += crate::historic_spent::calculate_account_spent(
                        bals,
                        chunk_start_sec,
                        effective_end_sec,
                    );
                }
            }
            Pence::from_pounds_f32(s)
        } else {
            Pence::ZERO
        };

        let spending_pace = chunk_spent.checked_div_days(chunk_days_elapsed as i64);

        cumulative_spent += chunk_spent;
        cumulative_days_elapsed += chunk_days_elapsed;
        let cumulative_pace = cumulative_spent.checked_div_days(cumulative_days_elapsed as i64);

        let is_over_target = spending_pace > max_per_day;
        let difference_from_max = spending_pace - max_per_day;

        let chunk_label = if start_day == end_day {
            format!("Day {}", start_day)
        } else {
            format!("Days {}–{}", start_day, end_day)
        };

        let date_range_formatted = format!(
            "{} – {}",
            chunk_start_date.format("%d %b"),
            chunk_end_date.format("%d %b")
        );

        chunks.push(SpendingPaceChunkDto {
            chunk_index,
            label: chunk_label,
            date_range: date_range_formatted.clone(),
            date_range_str: date_range_formatted,
            start_date: chunk_start_date.to_string(),
            end_date: chunk_end_date.to_string(),
            start_day,
            end_day,
            days_in_chunk,
            days_elapsed: chunk_days_elapsed,
            total_spent: chunk_spent,
            spending_pace,
            pace: spending_pace,
            cumulative_spent,
            cumulative_days_elapsed,
            cumulative_pace,
            target_max_pace: max_per_day,
            difference_from_max,
            is_current,
            is_future,
            is_over_target,
            is_over_budget: is_over_target,
        });

        start_day += 5;
        chunk_index += 1;
    }

    let total_spent = cumulative_spent;
    let actual_daily_spend = total_spent.checked_div_days(days_elapsed as i64);

    let (_daily_overspend, is_behind_baseline, absolute_baseline_diff_total) =
        compute_daily_overspend(actual_daily_spend, max_per_day);

    let chart_data = serde_json::json!({
        "isCurrentCycle": is_current_cycle,
        "daysInCycle": days_in_cycle,
        "daysElapsed": days_elapsed,
        "monthlyBudget": monthly_budget,
        "maxPerDay": max_per_day,
        "totalSpent": total_spent,
        "actualDailySpend": actual_daily_spend,
        "cycleDateRange": cycle_date_range,
        "chunks": chunks.iter().map(|c| {
            serde_json::json!({
                "chunkIndex": c.chunk_index,
                "label": c.label,
                "dateRangeStr": c.date_range_str,
                "startDate": c.start_date,
                "endDate": c.end_date,
                "startDay": c.start_day,
                "endDay": c.end_day,
                "daysInChunk": c.days_in_chunk,
                "daysElapsed": c.days_elapsed,
                "totalSpent": c.total_spent,
                "spendingPace": c.spending_pace,
                "cumulativeSpent": c.cumulative_spent,
                "cumulativeDaysElapsed": c.cumulative_days_elapsed,
                "cumulativePace": c.cumulative_pace,
                "targetMaxPace": c.target_max_pace,
                "differenceFromMax": c.difference_from_max,
                "isOverBudget": c.is_over_budget,
                "isCurrent": c.is_current,
                "isFuture": c.is_future
            })
        }).collect::<Vec<_>>()
    });

    let chart_json = serde_json::to_string(&chart_data).unwrap_or_else(|_| "{}".to_string());

    let has_prev_cycle = safe_offset < available_cycles_count.saturating_sub(1);
    let has_next_cycle = safe_offset > 0;
    let prev_cycle_offset = (safe_offset + 1) as i32;
    let next_cycle_offset = (safe_offset.saturating_sub(1)) as i32;

    let tmpl = SpendingPaceTemplate {
        days_elapsed,
        days_in_cycle,
        max_per_day,
        monthly_budget,
        actual_daily_spend,
        spent_this_month: total_spent,
        absolute_baseline_diff_total,
        is_behind_baseline,
        chunks,
        chart_json,
        cycle_offset: safe_offset as i32,
        available_cycles_count,
        is_current_cycle,
        cycle_date_range,
        has_prev_cycle,
        has_next_cycle,
        prev_cycle_offset,
        next_cycle_offset,
    };

    tmpl.render()
        .map(axum::response::Html)
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pot_baseline_diff_total_cash_to_get_back_to_max() {
        // If MAX/day is £20.00 and Left per day in pot is £15.00 with 10 days until payday:
        // Total cash needed in pot to get back to MAX/day is (£20.00 - £15.00) * 10 = £50.00
        let left_per_day = Pence::from_pounds_f64(15.00);
        let max_per_day = Pence::from_pounds_f64(20.00);
        let (diff, is_behind, abs_diff) = compute_pot_baseline_diff(left_per_day, max_per_day, 10);
        assert!(is_behind);
        assert_eq!(diff, Pence::from_pounds_f64(-50.00));
        assert_eq!(abs_diff, Pence::from_pounds_f64(50.00));
        assert_eq!(format!("{}", abs_diff), "50.00");

        // When ahead of baseline (£25.00/day vs £20.00/day over 10 days): £50.00 surplus
        let ahead_per_day = Pence::from_pounds_f64(25.00);
        let (diff2, is_behind2, abs_diff2) =
            compute_pot_baseline_diff(ahead_per_day, max_per_day, 10);
        assert!(!is_behind2);
        assert_eq!(diff2, Pence::from_pounds_f64(50.00));
        assert_eq!(abs_diff2, Pence::from_pounds_f64(50.00));
    }

    #[test]
    fn test_daily_overspend_per_day_in_spent_this_month() {
        // User example: if current pace is £25.00/day and baseline MAX is £10.00/day,
        // overspent by £15.00 per day
        let current_pace = Pence::from_pounds_f64(25.00);
        let baseline_max = Pence::from_pounds_f64(10.00);
        let (daily_diff, is_overspent, abs_daily) =
            compute_daily_overspend(current_pace, baseline_max);
        assert!(is_overspent);
        assert_eq!(daily_diff, Pence::from_pounds_f64(15.00));
        assert_eq!(abs_daily, Pence::from_pounds_f64(15.00));
        assert_eq!(format!("{}", abs_daily), "15.00");
    }

    #[test]
    fn test_baseline_formula_identity() {
        // baseline = (allowance from monthly spending plan) + (all outgoings)
        //          = (income) - (all items from saving plan together)
        let income = Pence::from_pounds_f64(3450.00);
        let outgoings = Pence::from_pounds_f64(1200.00);
        let savings_allocation = Pence::from_pounds_f64(500.00);
        let surplus = income - outgoings - savings_allocation; // 1750.00

        let baseline_from_allowance = surplus + outgoings; // 2950.00
        let baseline_from_income = income - savings_allocation; // 2950.00

        assert_eq!(baseline_from_allowance, baseline_from_income);
        assert_eq!(baseline_from_allowance, Pence::from_pounds_f64(2950.00));
    }

    #[test]
    fn test_bills_only_baseline_formula() {
        // bills_only_baseline = (current spending plan allowance) + (sum of all bills)
        let surplus = Pence::from_pounds_f64(1750.00);
        let bills_cost = Pence::from_pounds_f64(450.00);
        let bills_only_baseline = surplus + bills_cost; // 2200.00
        assert_eq!(bills_only_baseline, Pence::from_pounds_f64(2200.00));
    }

    #[test]
    fn test_spending_pace_chunk_calculations() {
        // 5 days elapsed, £150 spent -> £30.00 / day
        let total_spent = Pence::from_pounds_f64(150.00);
        let days_elapsed = 5i64;
        let pace = total_spent.checked_div_days(days_elapsed);
        assert_eq!(pace, Pence::from_pounds_f64(30.00));

        let max_per_day = Pence::from_pounds_f64(12.56);
        let diff = pace - max_per_day;
        assert_eq!(diff, Pence::from_pounds_f64(17.44));
        assert!(pace > max_per_day);
    }

    #[test]
    fn test_spog_allowances_align_with_savings_plan_breadline() {
        // Jason's exact real-world numbers:
        // Income = £2,642.83
        // Monthly recurring outgoings = £689.97 (or ~£708.84)
        // Savings Plan percentage = 60% -> £1,585.70
        let income = Pence::from_pounds_f64(2642.83);
        let monthly_outgoings = Pence::from_pounds_f64(689.97);
        let savings_percent = 60;
        let savings_cost = income * (savings_percent as f64 / 100.0);
        let surplus = (income - monthly_outgoings - savings_cost).max(Pence::ZERO);

        // Savings plan breadline month: £367.16
        assert_eq!(format!("{}", surplus), "367.16");

        // 30 days breadline day: £12.24
        let max_per_day_30 = surplus.checked_div_days(30);
        assert_eq!(format!("{}", max_per_day_30), "12.24");

        // 31 days breadline day: £11.84
        let max_per_day_31 = surplus.checked_div_days(31);
        assert_eq!(format!("{}", max_per_day_31), "11.84");

        // Week allowance:
        let max_per_week = max_per_day_30 * 7i64;
        assert_eq!(format!("{}", max_per_week), "85.68");
        assert!(surplus > Pence::ZERO);
    }

    #[test]
    fn test_yearly_bills_reserve_must_not_inflate_spog_outgoings_or_crush_allowances() {
        // Even if yearly bills reserve calculation is £1,652.94 across upcoming yearly bills,
        // it is a sinking fund transfer recommendation, NOT a current-month direct outgoing.
        // It must NEVER be added to monthly_outgoings or pending_outgoings, which would drive surplus to £0.00.
        let income = Pence::from_pounds_f64(2642.83);
        let direct_outgoings = Pence::from_pounds_f64(708.84);
        let savings_cost = income * 0.60;
        let yearly_bills_sinking_fund_reserve = Pence::from_pounds_f64(1652.94);

        // If erroneously added to outgoings:
        let bad_outgoings = direct_outgoings + yearly_bills_sinking_fund_reserve; // 2361.78
        let bad_surplus = (income - bad_outgoings - savings_cost).max(Pence::ZERO);
        assert_eq!(bad_surplus, Pence::ZERO); // Demonstrates the exact bug user experienced!

        // Correct calculation: outgoings on SPOG must only include direct cycle outgoings
        let true_surplus = (income - direct_outgoings - savings_cost).max(Pence::ZERO);
        assert_eq!(format!("{}", true_surplus), "348.29");
        assert!(true_surplus > Pence::ZERO);
        let max_per_day = true_surplus.checked_div_days(31);
        assert_eq!(format!("{}", max_per_day), "11.24");
    }

    #[test]
    fn test_spending_section_account_name_uses_account_name_not_nickname() {
        let statuses = vec![
            SpogAccountStatusDto {
                id: 8638,
                name: "Monzo".to_string(),
                nickname: Some("".to_string()),
                account_type: "DEBIT".to_string(),
                latest_balance: Pence::ZERO,
                latest_balance_timestamp: None,
                time_ago: String::new(),
                already_paid: Pence::ZERO,
                pending: Pence::ZERO,
                adjusted_available: Pence::ZERO,
                limit: Pence::ZERO,
                interest_rate: None,
                freshness_status: String::new(),
                freshness_message: String::new(),
            },
            SpogAccountStatusDto {
                id: 94,
                name: "Revolut 🧿".to_string(),
                nickname: Some("Revo".to_string()),
                account_type: "DEBIT".to_string(),
                latest_balance: Pence::ZERO,
                latest_balance_timestamp: None,
                time_ago: String::new(),
                already_paid: Pence::ZERO,
                pending: Pence::ZERO,
                adjusted_available: Pence::ZERO,
                limit: Pence::ZERO,
                interest_rate: None,
                freshness_status: String::new(),
                freshness_message: String::new(),
            },
        ];

        assert_eq!(
            resolve_spending_section_account_name(&statuses, 8638).as_deref(),
            Some("Monzo"),
            "Empty nickname must not produce () — should always show account name"
        );
        assert_eq!(
            resolve_spending_section_account_name(&statuses, 94).as_deref(),
            Some("Revolut 🧿"),
            "Should show account name rather than nickname"
        );
        assert_eq!(resolve_spending_section_account_name(&statuses, 999), None);
    }

    #[test]
    fn test_spog_and_historic_spent_share_exact_synthesized_pot_spend() {
        let day = 86_400;
        let start_sec = 1_000_000;
        let t_day15 = start_sec + 15 * day;
        let now_sec = start_sec + 25 * day;
        let end_sec = start_sec + 30 * day;

        let pot1 = crate::historic_spent::PotRecord {
            id: 1,
            name: "Pot 1".to_string(),
            created_at: Some(start_sec - 100),
            last_updated: Some(t_day15),
            archived: true,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![1, 2],
        };
        let pot2 = crate::historic_spent::PotRecord {
            id: 2,
            name: "Pot 2".to_string(),
            created_at: Some(t_day15),
            last_updated: Some(t_day15),
            archived: false,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![2, 3],
        };
        let pots = vec![pot1, pot2];

        let mut balance_map: std::collections::HashMap<i64, Vec<(i64, f32)>> =
            std::collections::HashMap::new();
        // Account 1: £40 while in Pot 1, £50 on Day 20 after removal (must be excluded)
        balance_map.insert(
            1,
            vec![
                (start_sec - 10, 200.0),
                (start_sec + 5 * day, 160.0),
                (start_sec + 20 * day, 110.0),
            ],
        );
        // Account 2: £30 in Pot 1
        balance_map.insert(
            2,
            vec![(start_sec - 10, 200.0), (start_sec + 8 * day, 170.0)],
        );
        // Account 3: £15.45 on Day 14 (before Pot 2) + £31.72 on Day 16
        balance_map.insert(
            3,
            vec![
                (start_sec - 10, 428.45),
                (start_sec + 14 * day, 413.00),
                (start_sec + 16 * day, 381.28),
            ],
        );

        let spog_spent =
            compute_spog_spent_this_month(&pots, &balance_map, start_sec, end_sec, now_sec, None);

        let historic_intervals = crate::historic_spent::resolve_cycle_pot_intervals(
            &pots, start_sec, end_sec, false, None,
        );
        let (historic_spent, _, _) = crate::historic_spent::compute_cycle_synthesized_pot_spend(
            &historic_intervals,
            &balance_map,
            &std::collections::HashMap::new(),
            start_sec,
            end_sec,
            now_sec,
            false,
        );

        assert_eq!(spog_spent, Pence::from_pounds_f64(117.17));
        assert_eq!(spog_spent, historic_spent);
    }

    #[test]
    fn test_resolve_cycle_pot_intervals_respects_as_of_time_travel_cutoff() {
        let day = 86_400;
        let start_sec = 1_000_000;
        let t_day10 = start_sec + 10 * day;
        let t_day20 = start_sec + 20 * day;
        let end_sec = start_sec + 30 * day;

        let pot1 = crate::historic_spent::PotRecord {
            id: 1,
            name: "Pot 1".to_string(),
            created_at: Some(start_sec),
            last_updated: Some(t_day20),
            archived: true,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![10],
        };
        let pot2 = crate::historic_spent::PotRecord {
            id: 2,
            name: "Pot 2".to_string(),
            created_at: Some(t_day20),
            last_updated: Some(t_day20),
            archived: false,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![10, 20],
        };
        let pots = vec![pot1, pot2];

        let intervals = crate::historic_spent::resolve_cycle_pot_intervals(
            &pots,
            start_sec,
            end_sec,
            true,
            Some(t_day10),
        );
        assert_eq!(intervals.len(), 1);
        assert_eq!(intervals[0].pot.id, 1);
        assert!(!intervals[0].pot.archived);

        let mut balance_map: std::collections::HashMap<i64, Vec<(i64, f32)>> =
            std::collections::HashMap::new();
        balance_map.insert(
            10,
            vec![(start_sec - 10, 200.0), (start_sec + 5 * day, 175.0)], // -25
        );
        // Account 20 spent £50 on Day 4, but wasn't in any pot as of Day 10!
        balance_map.insert(
            20,
            vec![(start_sec - 10, 300.0), (start_sec + 4 * day, 250.0)],
        );

        let spog_as_of_day10 = compute_spog_spent_this_month(
            &pots,
            &balance_map,
            start_sec,
            end_sec,
            t_day10,
            Some(t_day10),
        );
        assert_eq!(spog_as_of_day10, Pence::from_pounds_f64(25.00));
    }

    #[test]
    fn test_resolve_as_of_active_pot_id_returns_historical_pot_or_none() {
        let day = 86_400;
        let start_sec = 1_000_000;
        let t_day5 = start_sec + 5 * day;
        let t_day10 = start_sec + 10 * day;
        let t_day20 = start_sec + 20 * day;
        let end_sec = start_sec + 30 * day;

        let pot1 = crate::historic_spent::PotRecord {
            id: 101,
            name: "Historical Pot".to_string(),
            created_at: Some(start_sec),
            last_updated: Some(t_day20),
            archived: true,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![10],
        };
        let pot2 = crate::historic_spent::PotRecord {
            id: 202,
            name: "Future Pot".to_string(),
            created_at: Some(t_day20),
            last_updated: Some(t_day20),
            archived: false,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![10, 20],
        };

        let intervals_day10 = crate::historic_spent::resolve_cycle_pot_intervals(
            &[pot1.clone(), pot2],
            start_sec,
            end_sec,
            true,
            Some(t_day10),
        );
        assert_eq!(resolve_as_of_active_pot_id(&intervals_day10), Some(101));

        // If the only pot was already archived before Day 10, there is NO active pot as of Day 10
        let archived_early = crate::historic_spent::PotRecord {
            id: 101,
            name: "Archived Early".to_string(),
            created_at: Some(start_sec),
            last_updated: Some(t_day5),
            archived: true,
            food: None,
            fuel: None,
            transport: None,
            fun: None,
            accounts: vec![10],
        };
        let intervals_none = crate::historic_spent::resolve_cycle_pot_intervals(
            &[archived_early],
            start_sec,
            end_sec,
            true,
            Some(t_day10),
        );
        assert_eq!(resolve_as_of_active_pot_id(&intervals_none), None);
    }

    #[test]
    fn test_spog_spending_plan_dto_totals() {
        let sections = vec![
            SpogSpendingSectionDto {
                heading: "Food".to_string(),
                planned_amount: Pence(20000),
                actual_spent: Pence(5000),
                remaining: Pence(15000),
                account_name: None,
                is_grouped_sub_pot: false,
                grouped_categories: vec![],
                breakdown_tooltip: None,
            },
            SpogSpendingSectionDto {
                heading: "Fuel".to_string(),
                planned_amount: Pence(9050),
                actual_spent: Pence(0),
                remaining: Pence(9050),
                account_name: None,
                is_grouped_sub_pot: false,
                grouped_categories: vec![],
                breakdown_tooltip: None,
            },
        ];
        let planned_sections_total: Pence = sections.iter().map(|s| s.planned_amount).sum();
        let max_monthly_allowance = Pence(50000);
        let allowance_comparison =
            crate::pot::compare_to_allowance(planned_sections_total, max_monthly_allowance);

        let dto = SpogSpendingPlanDto {
            name: "Standard".to_string(),
            max_monthly_allowance,
            spent_this_month: Pence(5000),
            remaining_allowance: Pence(45000),
            sections,
            planned_sections_total,
            allowance_comparison,
            remaining_essentials: Pence(24050),
            adjusted_fun: Pence(20950),
            is_deficit: false,
            absolute_deficit: Pence::ZERO,
            fun_left_per_day: Pence(698),
            days_until_next_payday: 30,
            actual_monthly_pot_balance: Pence(40000),
        };

        let val = serde_json::to_value(&dto).expect("serialize SpogSpendingPlanDto");
        assert_eq!(val["plannedSectionsTotal"], serde_json::json!(290.5));
        assert_eq!(val["allowanceComparison"]["plannedTotal"], serde_json::json!(290.5));
        assert_eq!(val["allowanceComparison"]["maxAllowance"], serde_json::json!(500.0));
        assert_eq!(val["allowanceComparison"]["difference"], serde_json::json!(209.5));
        assert_eq!(val["allowanceComparison"]["isOverAllowance"], serde_json::json!(false));
    }

    #[test]
    fn test_build_spog_spending_sections_matches_pot_parser_for_strings_and_negatives() {
        let json = r#"[
            {"heading":"Food","amount":216.67,"accountId":null},
            {"heading":"Fuel","amount":"33.33","accountId":null},
            {"heading":"Extra","amount":0.30,"accountId":null},
            {"heading":"BadNeg","amount":-25,"accountId":null}
        ]"#;
        let sections = build_spog_spending_sections(
            Some(json),
            None,
            None,
            None,
            None,
            None,
            None,
            &[],
            &std::collections::HashMap::new(),
            0,
            0,
            15,
            30,
        );
        let spog_total: Pence = sections.iter().map(|s| s.planned_amount).sum();
        let pot_total = crate::pot::parse_sections_total_pence(Some(json), None, None, None);
        assert_eq!(spog_total, Pence(25030));
        assert_eq!(spog_total, pot_total);
        assert_eq!(sections.len(), 4);
        assert_eq!(sections[1].planned_amount, Pence(3333));
        assert_eq!(sections[3].planned_amount, Pence::ZERO);
    }

    fn make_spog_test_outgoing(
        id: i64,
        name: &str,
        cost: f32,
        day: i32,
        month: Option<i32>,
        account_id: Option<i64>,
        bill: bool,
        rent: bool,
    ) -> Outgoing {
        Outgoing {
            id,
            name: name.to_string(),
            cost,
            outgoing_day: day,
            outgoing_month: month,
            year_interval: Some(1),
            starting_year: Some(2026),
            bill: Some(bill),
            rent: Some(rent),
            hidden_from_total: Some(false),
            paused: Some(false),
            pause_reason: None,
            paused_at: None,
            user_id: "jason".to_string(),
            account_id,
            account_name: None,
            account_type: None,
            archived: Some(false),
        }
    }

    #[test]
    fn test_payday_cycle_outgoings_mark_future_cycle_bills_as_pending_not_paid() {
        // Reproduces jason@urawizard.com on payday Monday 2026-11-30 (nominal payday 31, cycle Nov 30 -> Dec 31):
        // Every recurring outgoing on days 2..28 + December yearly bills must be PENDING, NOT PAID!
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let outgoings = vec![
            make_spog_test_outgoing(1, "House Loan", 246.64, 2, None, Some(10), true, true),
            make_spog_test_outgoing(2, "Council Tax", 149.00, 8, None, Some(20), true, false),
            make_spog_test_outgoing(3, "Zen Internet", 39.00, 27, None, Some(10), true, false),
            make_spog_test_outgoing(4, "Car Insurance", 961.61, 29, Some(12), Some(20), true, false),
            make_spog_test_outgoing(5, "Nov Yearly", 80.00, 15, Some(11), Some(10), true, false),
        ];

        let summary = compute_cycle_outgoings_summary(&outgoings, today, 31);
        assert_eq!(summary.completed_outgoings, Pence::ZERO);
        // Pending includes BOTH recurring monthly + cycle yearly bills (246.64 + 149 + 39 + 961.61 = 1396.25)
        assert_eq!(summary.pending_outgoings, Pence::from_pounds_f64(1396.25));
        // Budget outgoing_total is strictly recurring monthly outgoings (246.64 + 149 + 39 = 434.64)
        // so December yearly bills never zero out monthly Living Allowance!
        assert_eq!(summary.outgoing_total, Pence::from_pounds_f64(434.64));
        assert_eq!(summary.cycle_yearly_total, Pence::from_pounds_f64(961.61));
        assert_eq!(summary.rent_cost, Pence::from_pounds_f64(246.64));

        // Account 10 (First Direct): 246.64 + 39.00 = 285.64 pending, 0 paid
        let acc10 = compute_account_cycle_outgoings(&outgoings, 10, today, 31);
        assert_eq!(acc10.already_paid, Pence::ZERO);
        assert_eq!(acc10.pending, Pence::from_pounds_f64(285.64));
        assert_eq!(acc10.latest_due_date, None);

        // Account 20 (Natwest): 149.00 + 961.61 = 1110.61 pending, 0 paid
        let acc20 = compute_account_cycle_outgoings(&outgoings, 20, today, 31);
        assert_eq!(acc20.already_paid, Pence::ZERO);
        assert_eq!(acc20.pending, Pence::from_pounds_f64(1110.61));

        // Mid-cycle on 2026-12-10: House Loan (Dec 2) & Council Tax (Dec 8) are paid; Zen (Dec 29) & Car Insurance (Dec 29) pending!
        let dec_10 = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let mid_summary = compute_cycle_outgoings_summary(&outgoings, dec_10, 31);
        assert_eq!(mid_summary.completed_outgoings, Pence::from_pounds_f64(395.64));
        assert_eq!(mid_summary.pending_outgoings, Pence::from_pounds_f64(1000.61));

        let mid_acc10 = compute_account_cycle_outgoings(&outgoings, 10, dec_10, 31);
        assert_eq!(mid_acc10.already_paid, Pence::from_pounds_f64(246.64));
        assert_eq!(mid_acc10.pending, Pence::from_pounds_f64(39.00));
        assert_eq!(
            mid_acc10.latest_due_date,
            Some(chrono::NaiveDate::from_ymd_opt(2026, 12, 2).unwrap())
        );
    }

    #[test]
    fn test_spog_surplus_and_baseline_deduct_yearly_bills_reserve_without_inflating_pending() {
        let income = Pence::from_pounds_f64(2642.83);
        let direct_outgoings = Pence::from_pounds_f64(708.84);
        let bills_cost = Pence::from_pounds_f64(500.00);
        let yearly_bills_reserve = Pence::from_pounds_f64(135.00);
        let savings_cost = income * 0.50; // 1321.42

        let (surplus, baseline, bills_only_baseline) = compute_spog_surplus_and_baselines(
            income,
            direct_outgoings,
            bills_cost,
            yearly_bills_reserve,
            savings_cost,
        );

        // Surplus aligns 1:1 with Savings Plan breadline: 2642.83 - 708.84 - 135.00 - 1321.42 = 477.57
        assert_eq!(surplus, Pence::from_pounds_f64(477.57));
        // Baseline = surplus + direct_outgoings + yearly_bills_reserve == income - savings_cost
        assert_eq!(baseline, income - savings_cost);
        assert_eq!(bills_only_baseline, surplus + bills_cost + yearly_bills_reserve);
    }

    #[test]
    fn test_build_spog_spending_sections_groups_shared_accounts_into_visual_sub_pots_without_double_deducting() {
        // Mirrors real user spending plan:
        // - Monzo (id 1): Food £279.82 + Vape £100.00 = £379.82, actual spend £2.10 -> £377.72 / £379.82
        // - Lloyds Premium Bonds OUT (id 2): Fuel £110 + Transport £125 + Campsite £50 = £285, spend £0 -> £285 / £285
        // - Revolut 🧿 (id 3): Fun £60 -> single normal row (NOT grouped)
        let json = r#"[
            {"heading":"Food","amount":279.82,"accountId":1},
            {"heading":"Fuel","amount":110.00,"accountId":2},
            {"heading":"Transport","amount":125.00,"accountId":2},
            {"heading":"Campsite","amount":50.00,"accountId":2},
            {"heading":"Fun","amount":60.00,"accountId":3},
            {"heading":"Vape","amount":100.00,"accountId":1}
        ]"#;

        let make_acc = |id: i64, name: &str| SpogAccountStatusDto {
            id,
            name: name.to_string(),
            nickname: None,
            account_type: "DEBIT".to_string(),
            latest_balance: Pence::ZERO,
            latest_balance_timestamp: None,
            time_ago: String::new(),
            already_paid: Pence::ZERO,
            pending: Pence::ZERO,
            adjusted_available: Pence::ZERO,
            limit: Pence::ZERO,
            interest_rate: None,
            freshness_status: String::new(),
            freshness_message: String::new(),
        };
        let statuses = vec![
            make_acc(1, "Monzo"),
            make_acc(2, "Lloyds Premium Bonds OUT"),
            make_acc(3, "Revolut 🧿"),
        ];

        let mut balance_map: std::collections::HashMap<i64, Vec<(i64, f32)>> =
            std::collections::HashMap::new();
        // Monzo spent £2.10 in cycle [1000, 5000]
        balance_map.insert(1, vec![(900, 500.00), (2000, 497.90)]);
        balance_map.insert(2, vec![(900, 285.00)]);
        balance_map.insert(3, vec![(900, 60.00)]);

        let sections = build_spog_spending_sections(
            Some(json),
            None,
            None,
            None,
            None,
            None,
            None,
            &statuses,
            &balance_map,
            1000,
            5000,
            31,
            31,
        );

        // 6 categories collapse to 3 rows in first-appearance order: Monzo, Lloyds, Fun
        assert_eq!(sections.len(), 3);

        // Row 0: Monzo -> (Food, Vape)
        assert!(sections[0].is_grouped_sub_pot);
        assert_eq!(sections[0].heading, "Monzo");
        assert_eq!(sections[0].grouped_categories, vec!["Food", "Vape"]);
        assert_eq!(sections[0].grouped_categories_label(), "Food, Vape");
        assert_eq!(sections[0].planned_amount, Pence::from_pounds_f64(379.82));
        assert_eq!(sections[0].actual_spent, Pence::from_pounds_f64(2.10));
        assert_eq!(sections[0].remaining, Pence::from_pounds_f64(377.72));

        // Row 1: Lloyds Premium Bonds OUT -> (Fuel, Transport, Campsite)
        assert!(sections[1].is_grouped_sub_pot);
        assert_eq!(sections[1].heading, "Lloyds Premium Bonds OUT");
        assert_eq!(
            sections[1].grouped_categories,
            vec!["Fuel", "Transport", "Campsite"]
        );
        assert_eq!(sections[1].grouped_categories_label(), "Fuel, Transport, Campsite");
        assert_eq!(sections[1].planned_amount, Pence::from_pounds_f64(285.00));
        assert_eq!(sections[1].actual_spent, Pence::ZERO);
        assert_eq!(sections[1].remaining, Pence::from_pounds_f64(285.00));

        // Row 2: Fun (Revolut 🧿) — single category stays ungrouped!
        assert!(!sections[2].is_grouped_sub_pot);
        assert_eq!(sections[2].heading, "Fun");
        assert_eq!(sections[2].account_name.as_deref(), Some("Revolut 🧿"));
        assert_eq!(sections[2].planned_amount, Pence::from_pounds_f64(60.00));
        assert_eq!(sections[2].remaining, Pence::from_pounds_f64(60.00));

        // Totals remain exact with ZERO double-deduction of £2.10!
        let planned_total: Pence = sections.iter().map(|s| s.planned_amount).sum();
        let remaining_total: Pence = sections.iter().map(|s| s.remaining).sum();
        assert_eq!(planned_total, Pence::from_pounds_f64(724.82));
        assert_eq!(remaining_total, Pence::from_pounds_f64(722.72));
    }

    #[test]
    fn test_spog_surplus_in_living_off_savings_equals_spending_plan() {
        let spending_plan = Pence::from_pounds_f64(800.00);
        let outgoings = Pence::from_pounds_f64(1200.00);
        let bills_cost = Pence::from_pounds_f64(600.00);
        let yearly_reserve = Pence::from_pounds_f64(150.00);
        let incoming_total = Pence::from_pounds_f64(2150.00);
        let savings_plan_cost = Pence::ZERO;

        let (surplus, baseline, bills_only_baseline) = compute_spog_surplus_and_baselines(
            incoming_total,
            outgoings,
            bills_cost,
            yearly_reserve,
            savings_plan_cost,
        );

        assert_eq!(surplus, spending_plan);
        assert_eq!(baseline, incoming_total);
        assert_eq!(bills_only_baseline, spending_plan + bills_cost + yearly_reserve);
    }

    #[test]
    fn test_spog_dynamic_spending_plan_from_selected_plan_aligns_with_surplus() {
        let gruelling_total = Pence::from_pence(crate::savings_only::GRUELLING_TOTAL_PENCE);
        let gruelling_sections = vec![("Food".to_string(), gruelling_total, None)];

        let dto = assemble_spog_spending_plan(
            "Gruelling".to_string(),
            &gruelling_sections,
            &[],
            &std::collections::HashMap::new(),
            1000,
            5000,
            15,
            30,
            gruelling_total,
            Pence::ZERO,
            Pence::from_pounds_f64(216.67),
        );

        assert_eq!(dto.name, "Gruelling");
        assert_eq!(dto.sections.len(), 1);
        assert_eq!(dto.sections[0].heading, "Food");
        assert_eq!(dto.planned_sections_total, gruelling_total);
        assert_eq!(dto.max_monthly_allowance, gruelling_total);
        assert_eq!(dto.allowance_comparison.difference, Pence::ZERO);
        assert!(!dto.allowance_comparison.is_over_allowance);

        // Custom preset with custom sections aligns 1:1 with surplus
        let custom_total = Pence::from_pounds_f64(450.00);
        let custom_sections = vec![
            ("Food".to_string(), Pence::from_pounds_f64(300.00), None),
            ("Transport".to_string(), Pence::from_pounds_f64(150.00), None),
        ];
        let custom_dto = assemble_spog_spending_plan(
            "Lean Living".to_string(),
            &custom_sections,
            &[],
            &std::collections::HashMap::new(),
            1000,
            5000,
            15,
            30,
            custom_total,
            Pence::from_pounds_f64(50.00),
            Pence::from_pounds_f64(400.00),
        );
        assert_eq!(custom_dto.name, "Lean Living");
        assert_eq!(custom_dto.sections.len(), 2);
        assert_eq!(custom_dto.planned_sections_total, custom_total);
        assert_eq!(custom_dto.allowance_comparison.difference, Pence::ZERO);
    }
}
