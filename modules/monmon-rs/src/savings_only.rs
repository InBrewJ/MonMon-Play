use crate::money::Pence;
use crate::AppState;
use askama::Template;
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
};
use chrono::{Datelike, Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const GRUELLING_TOTAL_PENCE: i64 = 21667;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LivingOffSavingsSettings {
    pub enabled: bool,
    pub payday: i32,
    pub plan_key: String,
}

impl Default for LivingOffSavingsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            payday: 1,
            plan_key: "active_pot".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunwayStatus {
    Ok,
    Depleted,
    NoBurn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunwayProjection {
    pub pot: Pence,
    pub monthly_burn: Pence,
    pub full_months: i64,
    pub rem_days: i64,
    pub decimal_months: f64,
    pub estimated_runout_date: Option<NaiveDate>,
    pub status: RunwayStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSavingsAccount {
    pub id: i64,
    pub name: String,
    pub nickname: Option<String>,
    pub account_type: String,
    pub latest_balance: Pence,
    pub latest_balance_timestamp: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsOnlyAccountDto {
    pub id: i64,
    pub name: String,
    pub nickname: Option<String>,
    pub latest_balance: Pence,
    pub latest_balance_timestamp: Option<i64>,
    pub time_ago: String,
    pub excluded_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendingPlanOptionDto {
    pub key: String,
    pub name: String,
    pub total: Pence,
    pub sections: Vec<(String, Pence, Option<i64>)>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveIncomeContext {
    pub is_living_off_savings: bool,
    pub savings_plan_paused: bool,
    pub nominal_payday: i32,
    pub incoming_total: Pence,
    pub recurring_outgoings: Pence,
    pub yearly_bills_reserve: Pence,
    pub spending_plan_total: Pence,
    pub selected_plan: Option<SpendingPlanOptionDto>,
    pub short_term_savings_pot: Pence,
    pub runway: RunwayProjection,
    pub settings: LivingOffSavingsSettings,
}

/// Clamps a calendar payday to the valid day-of-month range `1..=31`.
pub fn clamp_payday(day: i32) -> i32 {
    day.clamp(1, 31)
}

/// Normalizes a spending plan selector key (`"active_pot"`, `"gruelling"`, or `"custom:<positive_i64>"`).
pub fn normalize_plan_key(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("").trim();
    if s == "active_pot" || s == "gruelling" {
        return s.to_string();
    }
    if let Some(rest) = s.strip_prefix("custom:") {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id) = rest.parse::<i64>() {
                if id > 0 {
                    return format!("custom:{}", id);
                }
            }
        }
    }
    "active_pot".to_string()
}

/// Resolves a spending plan option by key, falling back to `"active_pot"` if missing.
pub fn resolve_plan_option_by_key<'a>(
    options: &'a [SpendingPlanOptionDto],
    key: &str,
) -> Option<&'a SpendingPlanOptionDto> {
    let normalized = normalize_plan_key(Some(key));
    options
        .iter()
        .find(|opt| opt.key == normalized)
        .or_else(|| options.iter().find(|opt| opt.key == "active_pot"))
}

/// Adds `months` calendar months to `date`, clamping day-of-month to the target month's length.
pub fn add_months_clamped(date: NaiveDate, months: i64) -> NaiveDate {
    let total_months = (date.year() as i64) * 12 + ((date.month() - 1) as i64) + months;
    let new_year_i64 = total_months.div_euclid(12);
    let new_month = (total_months.rem_euclid(12) + 1) as u32;
    let new_year = new_year_i64.clamp(i32::MIN as i64 + 1, i32::MAX as i64 - 1) as i32;
    let dim = crate::anchoring::days_in_month(new_year, new_month);
    let new_day = date.day().min(dim);
    NaiveDate::from_ymd_opt(new_year, new_month, new_day).unwrap_or_else(|| {
        if months >= 0 {
            NaiveDate::MAX
        } else {
            NaiveDate::MIN
        }
    })
}

/// Projects remaining savings runway in calendar-stepped full months and floored remainder days.
pub fn compute_runway_projection(
    pot: Pence,
    monthly_burn: Pence,
    today: NaiveDate,
) -> RunwayProjection {
    let pot_clamped = pot.max(Pence::ZERO);
    let burn_clamped = monthly_burn.max(Pence::ZERO);

    if burn_clamped <= Pence::ZERO {
        return RunwayProjection {
            pot: pot_clamped,
            monthly_burn: Pence::ZERO,
            full_months: 0,
            rem_days: 0,
            decimal_months: 0.0,
            estimated_runout_date: None,
            status: RunwayStatus::NoBurn,
        };
    }

    if pot_clamped <= Pence::ZERO {
        return RunwayProjection {
            pot: Pence::ZERO,
            monthly_burn: burn_clamped,
            full_months: 0,
            rem_days: 0,
            decimal_months: 0.0,
            estimated_runout_date: None,
            status: RunwayStatus::Depleted,
        };
    }

    let pot_pence = pot_clamped.as_pence();
    let burn_pence = burn_clamped.as_pence();
    let full_months = pot_pence / burn_pence;
    let rem_pence = pot_pence % burn_pence;

    let anchor_date = add_months_clamped(today, full_months);
    let next_month_date = add_months_clamped(anchor_date, 1);
    let days_in_partial_month = (next_month_date - anchor_date).num_days().max(1);

    let rem_days =
        ((rem_pence as i128 * days_in_partial_month as i128) / burn_pence as i128) as i64;
    let estimated_runout_date = anchor_date.checked_add_days(Days::new(rem_days.max(0) as u64));
    let decimal_months = pot_pence as f64 / burn_pence as f64;

    RunwayProjection {
        pot: pot_clamped,
        monthly_burn: burn_clamped,
        full_months,
        rem_days,
        decimal_months,
        estimated_runout_date,
        status: RunwayStatus::Ok,
    }
}

/// Filters raw accounts to non-earmarked `SHORT_TERM_SAVINGS`, separating earmarked accounts with reasons.
pub fn filter_savings_only_accounts(
    accounts: Vec<RawSavingsAccount>,
    yearly_bills_account_id: Option<i64>,
    active_pot_account_ids: &HashSet<i64>,
) -> (Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence) {
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    let mut sum = Pence::ZERO;

    for acc in accounts {
        if !acc.account_type.trim().eq_ignore_ascii_case("SHORT_TERM_SAVINGS") {
            continue;
        }

        let time_ago = acc
            .latest_balance_timestamp
            .map(crate::spog::format_time_ago)
            .unwrap_or_else(|| "never".to_string());

        let excluded_reason = if yearly_bills_account_id == Some(acc.id) {
            Some("Yearly Bills Reserve".to_string())
        } else if active_pot_account_ids.contains(&acc.id) {
            Some("Active Monthly Pot".to_string())
        } else {
            None
        };

        let dto = SavingsOnlyAccountDto {
            id: acc.id,
            name: acc.name,
            nickname: acc.nickname,
            latest_balance: acc.latest_balance,
            latest_balance_timestamp: acc.latest_balance_timestamp,
            time_ago,
            excluded_reason: excluded_reason.clone(),
        };

        if excluded_reason.is_some() {
            excluded.push(dto);
        } else {
            sum += acc.latest_balance;
            included.push(dto);
        }
    }

    (included, excluded, sum.max(Pence::ZERO))
}

/// Loads persisted Living off Savings settings for `user_id` from `user_access`.
pub async fn load_living_off_savings_settings(
    pool: &PgPool,
    user_id: &str,
) -> LivingOffSavingsSettings {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    let row = sqlx::query(
        r#"
        SELECT
            COALESCE(living_off_savings, FALSE) AS living_off_savings,
            COALESCE(living_off_savings_payday, 1) AS living_off_savings_payday,
            COALESCE(living_off_savings_plan_key, 'active_pot') AS living_off_savings_plan_key
        FROM user_access
        WHERE userid = $1 OR user_id = $1 OR username = $1
        ORDER BY CASE WHEN userid = $1 OR user_id = $1 THEN 0 ELSE 1 END, id ASC
        LIMIT 1
        "#,
    )
    .bind(&resolved)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    match row {
        Some(r) => {
            let enabled: bool = r.try_get("living_off_savings").unwrap_or(false);
            let payday: i32 = r.try_get("living_off_savings_payday").unwrap_or(1);
            let plan_key_raw: Option<String> =
                r.try_get("living_off_savings_plan_key").ok();
            LivingOffSavingsSettings {
                enabled,
                payday: clamp_payday(payday),
                plan_key: normalize_plan_key(plan_key_raw.as_deref()),
            }
        }
        None => LivingOffSavingsSettings::default(),
    }
}

/// Persists Living off Savings settings for `user_id` on `user_access`.
pub async fn save_living_off_savings_settings(
    pool: &PgPool,
    user_id: &str,
    settings: &LivingOffSavingsSettings,
) -> Result<(), sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    let clamped_payday = clamp_payday(settings.payday);
    let normalized_key = normalize_plan_key(Some(&settings.plan_key));

    sqlx::query(
        r#"
        UPDATE user_access
        SET living_off_savings = $1,
            living_off_savings_payday = $2,
            living_off_savings_plan_key = $3,
            updated_at = NOW()
        WHERE userid = $4 OR user_id = $4 OR username = $4
        "#,
    )
    .bind(settings.enabled)
    .bind(clamped_payday)
    .bind(&normalized_key)
    .bind(&resolved)
    .execute(pool)
    .await?;

    Ok(())
}

/// Queries non-archived `SHORT_TERM_SAVINGS` accounts with PostgreSQL `LATERAL` latest balances
/// and filters out accounts earmarked for Yearly Bills Reserve or the active Monthly Pot.
pub async fn load_savings_only_accounts(
    pool: &PgPool,
    user_id: &str,
) -> Result<(Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence), sqlx::Error> {
    load_savings_only_accounts_as_of(pool, user_id, None).await
}

/// Queries `SHORT_TERM_SAVINGS` accounts and latest balances up to `as_of` (when provided)
/// and filters out accounts earmarked for Yearly Bills Reserve or the active Monthly Pot.
pub async fn load_savings_only_accounts_as_of(
    pool: &PgPool,
    user_id: &str,
    as_of: Option<NaiveDate>,
) -> Result<(Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence), sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    let as_of_epoch_end =
        as_of.map(|d| d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp());

    let account_rows = sqlx::query(
        r#"
        SELECT
            a.id,
            COALESCE(a.name, '') AS name,
            a.nickname,
            a.type AS account_type,
            COALESCE(b.value, 0.0)::real AS latest_balance,
            b.timestamp AS latest_balance_timestamp
        FROM account a
        LEFT JOIN LATERAL (
            SELECT value, timestamp
            FROM balance
            WHERE account_id = a.id
              AND (archived IS NULL OR archived = false)
              AND ($2::bigint IS NULL OR (CASE WHEN timestamp > 100000000000 THEN timestamp / 1000 ELSE timestamp END) <= $2)
            ORDER BY (CASE WHEN timestamp > 100000000000 THEN timestamp / 1000 ELSE timestamp END) DESC NULLS LAST, id DESC
            LIMIT 1
        ) b ON true
        WHERE COALESCE(a.user_id, a.userid, a."userId") = $1
          AND (
            ($2::bigint IS NULL AND (a.archived IS NULL OR a.archived = false))
            OR ($2::bigint IS NOT NULL
                AND (a.created_at IS NULL OR a.created_at = 0 OR (CASE WHEN a.created_at > 100000000000 THEN a.created_at / 1000 ELSE a.created_at END) <= $2)
                AND (a.archived IS NULL OR a.archived = false OR (a.archived_at IS NOT NULL AND (CASE WHEN a.archived_at > 100000000000 THEN a.archived_at / 1000 ELSE a.archived_at END) > $2)))
          )
          AND UPPER(a.type) = 'SHORT_TERM_SAVINGS'
        ORDER BY a.name ASC, a.id ASC
        "#,
    )
    .bind(&resolved)
    .bind(as_of_epoch_end)
    .fetch_all(pool)
    .await?;

    let yearly_bills_account_id: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT yearly_bills_account_id
        FROM user_access
        WHERE userid = $1 OR user_id = $1 OR username = $1
        ORDER BY CASE WHEN yearly_bills_account_id IS NOT NULL THEN 0 ELSE 1 END, id ASC
        LIMIT 1
        "#,
    )
    .bind(&resolved)
    .fetch_optional(pool)
    .await?
    .flatten();

    let active_pot_account_rows: Vec<i64> = sqlx::query_scalar(
        r#"
        SELECT pa.account_id
        FROM pot_accounts pa
        WHERE pa.pot_id = (
            SELECT p.id
            FROM pot p
            WHERE (p.userid = $1 OR p.user_id = $1)
              AND (p.archived IS NULL OR p.archived = false)
              AND p.type = 'MONTHLY'
            ORDER BY p.createdat DESC NULLS LAST, p.id DESC
            LIMIT 1
        )
        "#,
    )
    .bind(&resolved)
    .fetch_all(pool)
    .await?;

    let active_pot_account_ids: HashSet<i64> = active_pot_account_rows.into_iter().collect();

    let raw_accounts: Vec<RawSavingsAccount> = account_rows
        .into_iter()
        .map(|r| {
            let bal_f32: f32 = r.get("latest_balance");
            let ts_opt: Option<i64> = r.try_get("latest_balance_timestamp").ok().flatten();
            let ts_sec = ts_opt.map(|ts| if ts > 100_000_000_000 { ts / 1000 } else { ts });
            RawSavingsAccount {
                id: r.get("id"),
                name: r.get("name"),
                nickname: r.try_get("nickname").ok().flatten(),
                account_type: r.get("account_type"),
                latest_balance: Pence::from_pounds_f32(bal_f32),
                latest_balance_timestamp: ts_sec,
            }
        })
        .collect();

    Ok(filter_savings_only_accounts(
        raw_accounts,
        yearly_bills_account_id,
        &active_pot_account_ids,
    ))
}

/// Loads selectable spending plan options: Active Monthly Pot (if present), custom presets, and Gruelling.
pub async fn load_spending_plan_options(
    pool: &PgPool,
    user_id: &str,
) -> Result<Vec<SpendingPlanOptionDto>, sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    let mut options = Vec::new();

    let pot_row = sqlx::query(
        r#"
        SELECT spending_plan_name,
               spending_plan_sections_json,
               spending_plan_food,
               spending_plan_fuel,
               spending_plan_transport,
               food_account_id,
               fuel_account_id,
               transport_account_id
        FROM pot
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
          AND type = 'MONTHLY'
        ORDER BY createdat DESC NULLS LAST, id DESC
        LIMIT 1
        "#,
    )
    .bind(&resolved)
    .fetch_optional(pool)
    .await?;

    if let Some(r) = pot_row {
        let sp_name: Option<String> = r.try_get("spending_plan_name").ok().flatten();
        let sp_sections_json: Option<String> =
            r.try_get("spending_plan_sections_json").ok().flatten();
        let sp_food: Option<f32> = r.try_get("spending_plan_food").ok().flatten();
        let sp_fuel: Option<f32> = r.try_get("spending_plan_fuel").ok().flatten();
        let sp_trans: Option<f32> = r.try_get("spending_plan_transport").ok().flatten();
        let food_acc_id: Option<i64> = r.try_get("food_account_id").ok().flatten();
        let fuel_acc_id: Option<i64> = r.try_get("fuel_account_id").ok().flatten();
        let trans_acc_id: Option<i64> = r.try_get("transport_account_id").ok().flatten();

        let mut sections = crate::pot::parse_sections_json(sp_sections_json.as_deref());
        if sections.is_empty() {
            for (val_opt, label, acc_id) in [
                (sp_food, "Food", food_acc_id),
                (sp_fuel, "Fuel", fuel_acc_id),
                (sp_trans, "Transport", trans_acc_id),
            ] {
                if let Some(v) = val_opt {
                    if v.is_finite() && v > 0.0 {
                        sections.push((label.to_string(), Pence::from_pounds_f32(v), acc_id));
                    }
                }
            }
        }

        let total = crate::pot::parse_sections_total_pence(
            sp_sections_json.as_deref(),
            sp_food,
            sp_fuel,
            sp_trans,
        );
        let name = sp_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Active Monthly Pot".to_string());

        options.push(SpendingPlanOptionDto {
            key: "active_pot".to_string(),
            name,
            total,
            sections,
            source: "active_pot".to_string(),
        });
    }

    let custom_rows = sqlx::query(
        r#"
        SELECT id, name, COALESCE(sectionsjson, sections_json, '[]') AS sec_json
        FROM custom_spending_plan
        WHERE (userid = $1 OR user_id = $1)
          AND (archived IS NULL OR archived = false)
        ORDER BY name ASC, id ASC
        "#,
    )
    .bind(&resolved)
    .fetch_all(pool)
    .await?;

    for cr in custom_rows {
        let cid: i64 = cr.get("id");
        let cname: Option<String> = cr.try_get("name").ok().flatten();
        let cjson: String = cr.get("sec_json");
        let sections = crate::pot::parse_sections_json(Some(&cjson));
        let total: Pence = sections.iter().map(|(_, amt, _)| *amt).sum();
        let name = cname
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Custom Plan #{}", cid));

        options.push(SpendingPlanOptionDto {
            key: format!("custom:{}", cid),
            name,
            total,
            sections,
            source: "custom".to_string(),
        });
    }

    let gruelling_total = Pence::from_pence(GRUELLING_TOTAL_PENCE);
    options.push(SpendingPlanOptionDto {
        key: "gruelling".to_string(),
        name: "Gruelling".to_string(),
        total: gruelling_total,
        sections: vec![("Food".to_string(), gruelling_total, None)],
        source: "builtin".to_string(),
    });

    Ok(options)
}

/// Resolves the effective monthly income, payday, and Living off Savings context.
/// Time Travel (`as_of.is_some()`) always resolves historical DB `incoming` records.
pub async fn resolve_effective_income_context(
    pool: &PgPool,
    user_id: &str,
    as_of: Option<NaiveDate>,
) -> Result<EffectiveIncomeContext, sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    let settings = load_living_off_savings_settings(pool, &resolved).await;
    let today = as_of.unwrap_or_else(|| Local::now().date_naive());

    if as_of.is_some() || !settings.enabled {
        let incomings = crate::db::list_incomings_as_of(pool, &resolved, as_of).await?;
        let incoming_total = Pence::from_pounds_f32(incomings.iter().map(|i| i.net_value).sum());
        let nominal_payday = incomings
            .iter()
            .find(|i| i.payday.unwrap_or(false))
            .map(|i| clamp_payday(i.incoming_month_day))
            .unwrap_or(25);

        return Ok(EffectiveIncomeContext {
            is_living_off_savings: false,
            savings_plan_paused: false,
            nominal_payday,
            incoming_total,
            recurring_outgoings: Pence::ZERO,
            yearly_bills_reserve: Pence::ZERO,
            spending_plan_total: Pence::ZERO,
            selected_plan: None,
            short_term_savings_pot: Pence::ZERO,
            runway: compute_runway_projection(Pence::ZERO, Pence::ZERO, today),
            settings,
        });
    }

    let nominal_payday = clamp_payday(settings.payday);
    let outgoings = crate::db::list_outgoings_as_of(pool, &resolved, None).await?;
    let recurring_outgoings =
        Pence::from_pounds_f32(crate::models::total_monthly_recurring_outgoings(&outgoings));

    let yearly_reserve_info = crate::db::load_user_yearly_bills_reserve(
        pool,
        &resolved,
        today,
        nominal_payday,
        &outgoings,
        None,
    )
    .await;
    let yearly_bills_reserve = match yearly_reserve_info {
        Some(info) if info.calc.monthly_saving >= 0.005 => {
            Pence::from_pounds_f32(info.calc.monthly_saving)
        }
        _ => Pence::ZERO,
    };

    let plan_options = load_spending_plan_options(pool, &resolved).await?;
    let selected_plan = resolve_plan_option_by_key(&plan_options, &settings.plan_key).cloned();
    let spending_plan_total = selected_plan
        .as_ref()
        .map(|p| p.total)
        .unwrap_or(Pence::ZERO);

    let incoming_total = spending_plan_total + recurring_outgoings + yearly_bills_reserve;
    let (_, _, short_term_savings_pot) = load_savings_only_accounts(pool, &resolved).await?;
    let runway = compute_runway_projection(short_term_savings_pot, incoming_total, today);

    Ok(EffectiveIncomeContext {
        is_living_off_savings: true,
        savings_plan_paused: true,
        nominal_payday,
        incoming_total,
        recurring_outgoings,
        yearly_bills_reserve,
        spending_plan_total,
        selected_plan,
        short_term_savings_pot,
        runway,
        settings,
    })
}

/// Resolves the effective nominal payday (Living off Savings payday when active and not time-traveling,
/// otherwise the DB `incoming` payday with default `25`).
pub async fn resolve_effective_nominal_payday(
    pool: &PgPool,
    user_id: &str,
    as_of: Option<NaiveDate>,
) -> i32 {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;
    if as_of.is_none() {
        let settings = load_living_off_savings_settings(pool, &resolved).await;
        if settings.enabled {
            return clamp_payday(settings.payday);
        }
    }

    let incomings = crate::db::list_incomings_as_of(pool, &resolved, as_of)
        .await
        .unwrap_or_default();
    incomings
        .iter()
        .find(|i| i.payday.unwrap_or(false))
        .map(|i| clamp_payday(i.incoming_month_day))
        .unwrap_or(25)
}

pub fn runway_status_str(status: RunwayStatus) -> &'static str {
    match status {
        RunwayStatus::Ok => "ok",
        RunwayStatus::Depleted => "depleted",
        RunwayStatus::NoBurn => "no_burn",
    }
}

pub fn format_runway_months_days(runway: &RunwayProjection) -> String {
    match runway.status {
        RunwayStatus::Ok => {
            let m_unit = if runway.full_months == 1 { "month" } else { "months" };
            let d_unit = if runway.rem_days == 1 { "day" } else { "days" };
            format!("{} {}, {} {}", runway.full_months, m_unit, runway.rem_days, d_unit)
        }
        RunwayStatus::Depleted => "0 months, 0 days".to_string(),
        RunwayStatus::NoBurn => "No monthly burn".to_string(),
    }
}

pub fn format_runway_decimal_months(runway: &RunwayProjection) -> String {
    match runway.status {
        RunwayStatus::Ok => format!("{:.1} months", runway.decimal_months),
        RunwayStatus::Depleted | RunwayStatus::NoBurn => "0.0 months".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunwayMilestone {
    pub target_months: i64,
    pub extra_needed: Pence,
}

/// Computes the extra savings needed to reach `full_months + 1` and `full_months + 2` full months.
/// Returns `None` when monthly burn is zero (`RunwayStatus::NoBurn`).
pub fn compute_runway_milestones(runway: &RunwayProjection) -> Option<[RunwayMilestone; 2]> {
    if runway.status == RunwayStatus::NoBurn || runway.monthly_burn <= Pence::ZERO {
        return None;
    }

    let pot_pence = runway.pot.max(Pence::ZERO).as_pence() as i128;
    let burn_pence = runway.monthly_burn.as_pence() as i128;
    let base_months = runway.full_months.max(0) as i128;

    let m1 = base_months + 1;
    let extra_1 = ((m1 * burn_pence) - pot_pence).max(0).min(i64::MAX as i128) as i64;
    let m2 = base_months + 2;
    let extra_2 = ((m2 * burn_pence) - pot_pence).max(0).min(i64::MAX as i128) as i64;

    Some([
        RunwayMilestone {
            target_months: m1 as i64,
            extra_needed: Pence::from_pence(extra_1),
        },
        RunwayMilestone {
            target_months: m2 as i64,
            extra_needed: Pence::from_pence(extra_2),
        },
    ])
}

pub fn format_runway_milestone(m: &RunwayMilestone) -> String {
    let unit = if m.target_months == 1 { "month" } else { "months" };
    format!("£{} more for {} {}", m.extra_needed, m.target_months, unit)
}

pub fn format_runway_end_date(runway: &RunwayProjection) -> String {
    match runway.status {
        RunwayStatus::Ok => match runway.estimated_runout_date {
            Some(d) => format!("Est. until {}", d.format("%-d %b %Y")),
            None => "No estimated runout date".to_string(),
        },
        RunwayStatus::Depleted => "Pot depleted".to_string(),
        RunwayStatus::NoBurn => "No estimated runout date".to_string(),
    }
}

#[derive(Template)]
#[template(path = "savings_only.html")]
pub struct SavingsOnlyTemplate {
    pub is_living_off_savings: bool,
    pub nominal_payday: i32,
    pub anchored_payday_display: String,
    pub today_iso: String,
    pub pot: Pence,
    pub recurring_outgoings: Pence,
    pub yearly_bills_reserve: Pence,
    pub spending_plan_total: Pence,
    pub monthly_burn: Pence,
    pub runway: RunwayProjection,
    pub plan_options: Vec<SpendingPlanOptionDto>,
    pub selected_plan_key: String,
    pub included_accounts: Vec<SavingsOnlyAccountDto>,
    pub excluded_accounts: Vec<SavingsOnlyAccountDto>,
}

impl SavingsOnlyTemplate {
    pub fn runway_months_days_label(&self) -> String {
        format_runway_months_days(&self.runway)
    }

    pub fn runway_decimal_months_label(&self) -> String {
        format_runway_decimal_months(&self.runway)
    }

    pub fn runway_end_date_label(&self) -> String {
        format_runway_end_date(&self.runway)
    }

    pub fn has_runway_milestones(&self) -> bool {
        compute_runway_milestones(&self.runway).is_some()
    }

    pub fn runway_milestone_1_label(&self) -> String {
        compute_runway_milestones(&self.runway)
            .map(|[m1, _]| format_runway_milestone(&m1))
            .unwrap_or_default()
    }

    pub fn runway_milestone_2_label(&self) -> String {
        compute_runway_milestones(&self.runway)
            .map(|[_, m2]| format_runway_milestone(&m2))
            .unwrap_or_default()
    }

    pub fn payday_ordinal(&self) -> String {
        crate::anchoring::format_ordinal_day(self.nominal_payday.max(1) as u32)
    }

    pub fn pot_pence(&self) -> i64 {
        self.pot.as_pence()
    }

    pub fn recurring_outgoings_pence(&self) -> i64 {
        self.recurring_outgoings.as_pence()
    }

    pub fn yearly_bills_reserve_pence(&self) -> i64 {
        self.yearly_bills_reserve.as_pence()
    }
}

pub struct SavingsOnlySnapshot {
    pub user_id: String,
    pub today: NaiveDate,
    pub is_time_travel: bool,
    pub settings: LivingOffSavingsSettings,
    pub is_living_off_savings: bool,
    pub nominal_payday: i32,
    pub anchored_payday_date: NaiveDate,
    pub pot: Pence,
    pub recurring_outgoings: Pence,
    pub yearly_bills_reserve: Pence,
    pub spending_plan_total: Pence,
    pub monthly_burn: Pence,
    pub runway: RunwayProjection,
    pub plan_options: Vec<SpendingPlanOptionDto>,
    pub selected_plan: Option<SpendingPlanOptionDto>,
    pub selected_plan_key: String,
    pub included_accounts: Vec<SavingsOnlyAccountDto>,
    pub excluded_accounts: Vec<SavingsOnlyAccountDto>,
}

pub async fn load_savings_only_snapshot(
    pool: &PgPool,
    raw_user_id: &str,
    plan_override: Option<&str>,
    today: NaiveDate,
    is_time_travel: bool,
) -> Result<SavingsOnlySnapshot, sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, raw_user_id).await;
    let settings = load_living_off_savings_settings(pool, &resolved).await;
    let is_living_off_savings = settings.enabled && !is_time_travel;
    let as_of_opt = if is_time_travel { Some(today) } else { None };
    let as_of_epoch_end =
        as_of_opt.map(|d| d.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp());

    let (included_accounts, excluded_accounts, pot) =
        load_savings_only_accounts_as_of(pool, &resolved, as_of_opt).await?;
    let plan_options = load_spending_plan_options(pool, &resolved).await?;

    let requested_plan_key = plan_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_plan_key(Some(s)))
        .unwrap_or_else(|| settings.plan_key.clone());

    let selected_plan = resolve_plan_option_by_key(&plan_options, &requested_plan_key)
        .cloned()
        .or_else(|| plan_options.first().cloned());
    let selected_plan_key = selected_plan
        .as_ref()
        .map(|p| p.key.clone())
        .unwrap_or_else(|| "active_pot".to_string());

    let outgoings = crate::db::list_outgoings_as_of(pool, &resolved, as_of_opt).await?;
    let recurring_outgoings =
        Pence::from_pounds_f32(crate::models::total_monthly_recurring_outgoings(&outgoings));

    let nominal_payday = resolve_effective_nominal_payday(pool, &resolved, as_of_opt).await;
    let anchored_payday_date =
        crate::anchoring::get_actual_payday_date(nominal_payday, today.year(), today.month());

    let yearly_reserve_info = crate::db::load_user_yearly_bills_reserve(
        pool,
        &resolved,
        today,
        nominal_payday,
        &outgoings,
        as_of_epoch_end,
    )
    .await;
    let yearly_bills_reserve = match yearly_reserve_info {
        Some(info) if info.calc.monthly_saving >= 0.005 => {
            Pence::from_pounds_f32(info.calc.monthly_saving)
        }
        _ => Pence::ZERO,
    };

    let spending_plan_total = selected_plan
        .as_ref()
        .map(|p| p.total)
        .unwrap_or(Pence::ZERO);
    let monthly_burn = spending_plan_total + recurring_outgoings + yearly_bills_reserve;
    let runway = compute_runway_projection(pot, monthly_burn, today);

    Ok(SavingsOnlySnapshot {
        user_id: resolved,
        today,
        is_time_travel,
        settings,
        is_living_off_savings,
        nominal_payday,
        anchored_payday_date,
        pot,
        recurring_outgoings,
        yearly_bills_reserve,
        spending_plan_total,
        monthly_burn,
        runway,
        plan_options,
        selected_plan,
        selected_plan_key,
        included_accounts,
        excluded_accounts,
    })
}

pub fn build_status_json(
    user_id: &str,
    ctx: &EffectiveIncomeContext,
    today: NaiveDate,
) -> Value {
    let anchored_payday_date =
        crate::anchoring::get_actual_payday_date(ctx.nominal_payday, today.year(), today.month())
            .format("%Y-%m-%d")
            .to_string();

    serde_json::json!({
        "enabled": ctx.is_living_off_savings,
        "authenticated": true,
        "userId": user_id,
        "payday": ctx.nominal_payday,
        "anchoredPaydayDate": anchored_payday_date,
        "potPence": ctx.short_term_savings_pot.as_pence(),
        "monthlyBurnPence": ctx.runway.monthly_burn.as_pence(),
        "fullMonths": ctx.runway.full_months,
        "remDays": ctx.runway.rem_days,
        "decimalMonths": ctx.runway.decimal_months,
        "estimatedRunoutDate": ctx.runway.estimated_runout_date.map(|d| d.format("%Y-%m-%d").to_string()),
        "status": runway_status_str(ctx.runway.status),
        "spendingPlanName": ctx.selected_plan.as_ref().map(|p| p.name.clone()),
    })
}

pub fn unauthenticated_status_json() -> Value {
    serde_json::json!({
        "enabled": false,
        "authenticated": false,
        "userId": "guest",
        "payday": 1,
        "anchoredPaydayDate": Value::Null,
        "potPence": 0,
        "monthlyBurnPence": 0,
        "fullMonths": 0,
        "remDays": 0,
        "decimalMonths": 0.0,
        "estimatedRunoutDate": Value::Null,
        "status": "no_burn",
        "spendingPlanName": Value::Null,
    })
}

pub async fn get_savings_only_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers) {
        return Ok(crate::landing::auth_redirect(Some("/savingsOnly"))
            .await
            .into_response());
    }

    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);

    let snap = load_savings_only_snapshot(
        &state.pool,
        &raw_uid,
        query.get("plan").map(|s| s.as_str()),
        today,
        is_time_travel,
    )
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let tmpl = SavingsOnlyTemplate {
        is_living_off_savings: snap.is_living_off_savings,
        nominal_payday: snap.nominal_payday,
        anchored_payday_display: snap.anchored_payday_date.format("%-d %b %Y").to_string(),
        today_iso: snap.today.format("%Y-%m-%d").to_string(),
        pot: snap.pot,
        recurring_outgoings: snap.recurring_outgoings,
        yearly_bills_reserve: snap.yearly_bills_reserve,
        spending_plan_total: snap.spending_plan_total,
        monthly_burn: snap.monthly_burn,
        runway: snap.runway,
        plan_options: snap.plan_options,
        selected_plan_key: snap.selected_plan_key,
        included_accounts: snap.included_accounts,
        excluded_accounts: snap.excluded_accounts,
    };

    tmpl.render()
        .map(|h| Html(h).into_response())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn get_savings_only_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers) {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Unauthorized" })),
        )
            .into_response());
    }

    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);

    let snap = load_savings_only_snapshot(
        &state.pool,
        &raw_uid,
        query.get("plan").map(|s| s.as_str()),
        today,
        is_time_travel,
    )
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({
        "userId": snap.user_id,
        "today": snap.today.format("%Y-%m-%d").to_string(),
        "isTimeTravel": snap.is_time_travel,
        "settings": snap.settings,
        "isLivingOffSavings": snap.is_living_off_savings,
        "nominalPayday": snap.nominal_payday,
        "anchoredPaydayDate": snap.anchored_payday_date.format("%Y-%m-%d").to_string(),
        "pot": snap.pot,
        "potPence": snap.pot.as_pence(),
        "accounts": snap.included_accounts,
        "excludedAccounts": snap.excluded_accounts,
        "spendingPlans": snap.plan_options,
        "selectedPlanKey": snap.selected_plan_key,
        "selectedPlan": snap.selected_plan,
        "burnBreakdown": {
            "spendingPlan": snap.spending_plan_total,
            "spendingPlanPence": snap.spending_plan_total.as_pence(),
            "recurringOutgoings": snap.recurring_outgoings,
            "recurringOutgoingsPence": snap.recurring_outgoings.as_pence(),
            "yearlyBillsReserve": snap.yearly_bills_reserve,
            "yearlyBillsReservePence": snap.yearly_bills_reserve.as_pence(),
            "totalMonthlyBurn": snap.monthly_burn,
            "totalMonthlyBurnPence": snap.monthly_burn.as_pence(),
        },
        "runway": {
            "potPence": snap.runway.pot.as_pence(),
            "monthlyBurnPence": snap.runway.monthly_burn.as_pence(),
            "fullMonths": snap.runway.full_months,
            "remDays": snap.runway.rem_days,
            "decimalMonths": snap.runway.decimal_months,
            "estimatedRunoutDate": snap.runway.estimated_runout_date.map(|d| d.format("%Y-%m-%d").to_string()),
            "status": runway_status_str(snap.runway.status),
            "milestones": compute_runway_milestones(&snap.runway)
                .map(|ms| {
                    ms.into_iter()
                        .map(|m| {
                            serde_json::json!({
                                "targetMonths": m.target_months,
                                "extraNeededPence": m.extra_needed.as_pence(),
                                "label": format_runway_milestone(&m),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        }
    }))
    .into_response())
}

pub async fn get_savings_only_status_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers) {
        return Ok(Json(unauthenticated_status_json()));
    }

    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let resolved = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of = if is_time_travel { Some(today) } else { None };

    let ctx = resolve_effective_income_context(&state.pool, &resolved, as_of)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(build_status_json(&resolved, &ctx, today)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runway_exact_and_partial_months() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let proj = compute_runway_projection(
            Pence::from_pounds_f64(2500.0),
            Pence::from_pounds_f64(1000.0),
            today,
        );
        assert_eq!(proj.full_months, 2);
        assert_eq!(proj.rem_days, 14);
        assert!((proj.decimal_months - 2.5).abs() < 1e-9);
        assert_eq!(
            proj.estimated_runout_date,
            Some(NaiveDate::from_ymd_opt(2027, 2, 16).unwrap())
        );
        assert_eq!(proj.status, RunwayStatus::Ok);
    }

    #[test]
    fn test_runway_month_end_clamping_and_leap_year() {
        // Non-leap year: 2027-01-31 -> anchor 2027-02-28 -> next 2027-03-28 (28 days) -> +14 = 2027-03-14
        let jan_2027 = NaiveDate::from_ymd_opt(2027, 1, 31).unwrap();
        let proj_2027 = compute_runway_projection(
            Pence::from_pounds_f64(1500.0),
            Pence::from_pounds_f64(1000.0),
            jan_2027,
        );
        assert_eq!(proj_2027.full_months, 1);
        assert_eq!(proj_2027.rem_days, 14);
        assert_eq!(
            proj_2027.estimated_runout_date,
            Some(NaiveDate::from_ymd_opt(2027, 3, 14).unwrap())
        );
        assert_eq!(proj_2027.status, RunwayStatus::Ok);

        // Leap year: 2028-01-31 -> anchor 2028-02-29 -> next 2028-03-29 (29 days) -> +14 = 2028-03-14
        let jan_2028 = NaiveDate::from_ymd_opt(2028, 1, 31).unwrap();
        let proj_2028 = compute_runway_projection(
            Pence::from_pounds_f64(1500.0),
            Pence::from_pounds_f64(1000.0),
            jan_2028,
        );
        assert_eq!(proj_2028.full_months, 1);
        assert_eq!(proj_2028.rem_days, 14);
        assert_eq!(
            proj_2028.estimated_runout_date,
            Some(NaiveDate::from_ymd_opt(2028, 3, 14).unwrap())
        );
        assert_eq!(proj_2028.status, RunwayStatus::Ok);

        // Large pot: £500,000.00 / £1,000.00 burn = 500 months without panic or overflow
        let proj_large = compute_runway_projection(
            Pence::from_pounds_f64(500_000.0),
            Pence::from_pounds_f64(1000.0),
            jan_2027,
        );
        assert_eq!(proj_large.full_months, 500);
        assert_eq!(proj_large.rem_days, 0);
        assert_eq!(proj_large.status, RunwayStatus::Ok);
    }

    #[test]
    fn test_runway_zero_burn_and_depleted_pot() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();

        let no_burn = compute_runway_projection(
            Pence::from_pounds_f64(5000.0),
            Pence::ZERO,
            today,
        );
        assert_eq!(no_burn.status, RunwayStatus::NoBurn);
        assert_eq!(no_burn.estimated_runout_date, None);

        let zero_pot = compute_runway_projection(
            Pence::ZERO,
            Pence::from_pounds_f64(1000.0),
            today,
        );
        assert_eq!(zero_pot.status, RunwayStatus::Depleted);
        assert_eq!(zero_pot.full_months, 0);
        assert_eq!(zero_pot.rem_days, 0);
        assert_eq!(zero_pot.pot, Pence::ZERO);

        let neg_pot = compute_runway_projection(
            Pence(-5000),
            Pence::from_pounds_f64(1000.0),
            today,
        );
        assert_eq!(neg_pot.status, RunwayStatus::Depleted);
        assert_eq!(neg_pot.full_months, 0);
        assert_eq!(neg_pot.rem_days, 0);
        assert_eq!(neg_pot.pot, Pence::ZERO);
    }

    #[test]
    fn test_filter_accounts_strict_short_term_and_earmarked_exclusions() {
        let make_acc = |id: i64, name: &str, acc_type: &str, pence: i64| RawSavingsAccount {
            id,
            name: name.to_string(),
            nickname: None,
            account_type: acc_type.to_string(),
            latest_balance: Pence::from_pence(pence),
            latest_balance_timestamp: Some(1_700_000_000),
        };

        let accounts = vec![
            make_acc(1, "Emergency Pot", "SHORT_TERM_SAVINGS", 250_000),
            make_acc(2, "Yearly Bills Pot", "SHORT_TERM_SAVINGS", 120_000),
            make_acc(3, "Active Pot Savings", "SHORT_TERM_SAVINGS", 80_000),
            make_acc(4, "ISA", "LONG_TERM_SAVINGS", 900_000),
            make_acc(5, "Workplace Pension", "PENSION", 5_000_000),
            make_acc(6, "Index Fund", "INVESTMENT", 800_000),
            make_acc(7, "Joint Bills", "DEBIT_SHARED_BILLS", 40_000),
            make_acc(8, "Main Current", "CURRENT", 150_000),
            make_acc(9, "Monzo Debit", "DEBIT", 30_000),
            make_acc(10, "Amex", "CREDIT", 50_000),
            make_acc(11, "Car Loan", "LOAN", -400_000),
            make_acc(12, "Home Mortgage", "MORTGAGE", -10_000_000),
            make_acc(13, "Legacy Savings", "SAVINGS", 60_000),
        ];

        let mut active_pot_ids = HashSet::new();
        active_pot_ids.insert(3);

        let (included, excluded, pot) =
            filter_savings_only_accounts(accounts, Some(2), &active_pot_ids);

        assert_eq!(included.len(), 1);
        assert_eq!(included[0].id, 1);
        assert_eq!(included[0].excluded_reason, None);
        assert_eq!(pot, Pence::from_pence(250_000));

        assert_eq!(excluded.len(), 2);
        assert_eq!(excluded[0].id, 2);
        assert_eq!(
            excluded[0].excluded_reason.as_deref(),
            Some("Yearly Bills Reserve")
        );
        assert_eq!(excluded[1].id, 3);
        assert_eq!(
            excluded[1].excluded_reason.as_deref(),
            Some("Active Monthly Pot")
        );

        // When all SHORT_TERM_SAVINGS accounts are earmarked, included is empty and pot is ZERO
        let all_earmarked = vec![
            make_acc(2, "Yearly Bills Pot", "SHORT_TERM_SAVINGS", 120_000),
            make_acc(3, "Active Pot Savings", "SHORT_TERM_SAVINGS", 80_000),
        ];
        let (inc2, exc2, pot2) =
            filter_savings_only_accounts(all_earmarked, Some(2), &active_pot_ids);
        assert!(inc2.is_empty());
        assert_eq!(exc2.len(), 2);
        assert_eq!(pot2, Pence::ZERO);

        // Negative balance on an included SHORT_TERM_SAVINGS account floors the summed pot at ZERO
        let neg_included = vec![make_acc(14, "Overdrawn Savings", "SHORT_TERM_SAVINGS", -15_000)];
        let (inc3, exc3, pot3) =
            filter_savings_only_accounts(neg_included, None, &HashSet::new());
        assert_eq!(inc3.len(), 1);
        assert!(exc3.is_empty());
        assert_eq!(pot3, Pence::ZERO);
    }

    #[test]
    fn test_resolve_plan_option_missing_custom_falls_back_to_active_pot() {
        let active = SpendingPlanOptionDto {
            key: "active_pot".to_string(),
            name: "Monthly Pot".to_string(),
            total: Pence::from_pence(50_000),
            sections: vec![("Food".to_string(), Pence::from_pence(50_000), None)],
            source: "active_pot".to_string(),
        };
        let gruelling = SpendingPlanOptionDto {
            key: "gruelling".to_string(),
            name: "Gruelling".to_string(),
            total: Pence::from_pence(GRUELLING_TOTAL_PENCE),
            sections: vec![("Food".to_string(), Pence::from_pence(GRUELLING_TOTAL_PENCE), None)],
            source: "builtin".to_string(),
        };

        let opts = vec![active.clone(), gruelling];
        let resolved = resolve_plan_option_by_key(&opts, "custom:999");
        assert_eq!(resolved.map(|o| o.key.as_str()), Some("active_pot"));
        assert_eq!(resolve_plan_option_by_key(&[], "custom:999"), None);

        assert_eq!(normalize_plan_key(Some("active_pot")), "active_pot");
        assert_eq!(normalize_plan_key(Some("gruelling")), "gruelling");
        assert_eq!(normalize_plan_key(Some("custom:42")), "custom:42");
        assert_eq!(normalize_plan_key(Some("custom:0")), "active_pot");
        assert_eq!(normalize_plan_key(Some("custom:-5")), "active_pot");
        assert_eq!(normalize_plan_key(Some("custom:abc")), "active_pot");
        assert_eq!(normalize_plan_key(Some("bogus")), "active_pot");
        assert_eq!(normalize_plan_key(None), "active_pot");

        assert_eq!(clamp_payday(0), 1);
        assert_eq!(clamp_payday(-10), 1);
        assert_eq!(clamp_payday(35), 31);
        assert_eq!(clamp_payday(15), 15);
    }

    #[test]
    fn test_template_rendering_and_status_json_contract() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let runway = compute_runway_projection(
            Pence::from_pence(250_000),
            Pence::from_pence(100_000),
            today,
        );

        assert_eq!(runway_status_str(runway.status), "ok");
        assert_eq!(format_runway_months_days(&runway), "2 months, 14 days");
        assert_eq!(format_runway_decimal_months(&runway), "2.5 months");
        assert_eq!(format_runway_end_date(&runway), "Est. until 16 Feb 2027");

        let plan = SpendingPlanOptionDto {
            key: "gruelling".to_string(),
            name: "Gruelling".to_string(),
            total: Pence::from_pence(GRUELLING_TOTAL_PENCE),
            sections: vec![("Food".to_string(), Pence::from_pence(GRUELLING_TOTAL_PENCE), None)],
            source: "builtin".to_string(),
        };

        let tmpl = SavingsOnlyTemplate {
            is_living_off_savings: true,
            nominal_payday: 25,
            anchored_payday_display: "24 Dec 2026".to_string(),
            today_iso: "2026-12-02".to_string(),
            pot: Pence::from_pence(250_000),
            recurring_outgoings: Pence::from_pence(50_000),
            yearly_bills_reserve: Pence::from_pence(28_333),
            spending_plan_total: Pence::from_pence(GRUELLING_TOTAL_PENCE),
            monthly_burn: Pence::from_pence(100_000),
            runway: runway.clone(),
            plan_options: vec![plan.clone()],
            selected_plan_key: "gruelling".to_string(),
            included_accounts: vec![SavingsOnlyAccountDto {
                id: 1,
                name: "Emergency Pot".to_string(),
                nickname: None,
                latest_balance: Pence::from_pence(250_000),
                latest_balance_timestamp: Some(1_700_000_000),
                time_ago: "today".to_string(),
                excluded_reason: None,
            }],
            excluded_accounts: vec![SavingsOnlyAccountDto {
                id: 2,
                name: "Yearly Bills".to_string(),
                nickname: None,
                latest_balance: Pence::from_pence(120_000),
                latest_balance_timestamp: Some(1_700_000_000),
                time_ago: "today".to_string(),
                excluded_reason: Some("Yearly Bills Reserve".to_string()),
            }],
        };

        let html = tmpl.render().expect("SavingsOnlyTemplate should render cleanly");
        assert!(html.contains("id=\"runway-months-days\""));
        assert!(html.contains("2 months, 14 days"));
        assert!(html.contains("id=\"runway-decimal-months\""));
        assert!(html.contains("2.5 months"));
        assert!(html.contains("id=\"runway-end-date\""));
        assert!(html.contains("Est. until 16 Feb 2027"));
        assert!(html.contains("id=\"savings-only-pot-total\""));
        assert!(html.contains("id=\"savings-only-plan-select\""));
        assert!(html.contains("id=\"burn-spending-plan\""));
        assert!(html.contains("id=\"burn-monthly-total\""));
        assert!(html.contains("Yearly Bills Reserve"));
        assert!(html.contains("savings-only."));

        let ctx = EffectiveIncomeContext {
            is_living_off_savings: true,
            savings_plan_paused: true,
            nominal_payday: 25,
            incoming_total: Pence::from_pence(100_000),
            recurring_outgoings: Pence::from_pence(50_000),
            yearly_bills_reserve: Pence::from_pence(28_333),
            spending_plan_total: Pence::from_pence(GRUELLING_TOTAL_PENCE),
            selected_plan: Some(plan),
            short_term_savings_pot: Pence::from_pence(250_000),
            runway,
            settings: LivingOffSavingsSettings {
                enabled: true,
                payday: 25,
                plan_key: "gruelling".to_string(),
            },
        };

        let status = build_status_json("user-1", &ctx, today);
        assert_eq!(status["enabled"], true);
        assert_eq!(status["userId"], "user-1");
        assert_eq!(status["payday"], 25);
        assert_eq!(status["anchoredPaydayDate"], "2026-12-24");
        assert_eq!(status["potPence"], 250_000);
        assert_eq!(status["monthlyBurnPence"], 100_000);
        assert_eq!(status["fullMonths"], 2);
        assert_eq!(status["remDays"], 14);
        assert_eq!(status["decimalMonths"], 2.5);
        assert_eq!(status["estimatedRunoutDate"], "2027-02-16");
        assert_eq!(status["status"], "ok");
        assert_eq!(status["spendingPlanName"], "Gruelling");

        let guest = unauthenticated_status_json();
        assert_eq!(guest["enabled"], false);
        assert_eq!(guest["authenticated"], false);
        assert_eq!(guest["status"], "no_burn");

        // Disabled / Time-Travel context with non-zero salaried incoming_total must still report 0 burn
        let disabled_ctx = EffectiveIncomeContext {
            is_living_off_savings: false,
            savings_plan_paused: false,
            nominal_payday: 25,
            incoming_total: Pence::from_pence(350_000),
            recurring_outgoings: Pence::ZERO,
            yearly_bills_reserve: Pence::ZERO,
            spending_plan_total: Pence::ZERO,
            selected_plan: None,
            short_term_savings_pot: Pence::ZERO,
            runway: compute_runway_projection(Pence::ZERO, Pence::ZERO, today),
            settings: LivingOffSavingsSettings::default(),
        };
        let disabled_status = build_status_json("user-1", &disabled_ctx, today);
        assert_eq!(disabled_status["enabled"], false);
        assert_eq!(disabled_status["potPence"], 0);
        assert_eq!(disabled_status["monthlyBurnPence"], 0);
        assert_eq!(disabled_status["status"], "no_burn");
    }

    #[tokio::test]
    async fn test_savings_only_routes_reject_unauthenticated_even_with_userid_query() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://postgres:postgres@127.0.0.1:5434/monmon")
            .expect("lazy pool URL should parse");
        let state = Arc::new(AppState { pool });
        let headers = HeaderMap::new();
        let mut query = HashMap::new();
        query.insert("userId".to_string(), "demo".to_string());

        let page_resp = get_savings_only_page(State(state.clone()), headers.clone(), Query(query.clone()))
            .await
            .expect("unauthenticated page handler should return redirect response");
        assert!(page_resp.status().is_redirection());
        let loc = page_resp
            .headers()
            .get(axum::http::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(loc.starts_with("/login"), "expected redirect to /login, got {}", loc);

        let api_resp = get_savings_only_api(State(state.clone()), headers.clone(), Query(query))
            .await
            .expect("unauthenticated api handler should return 401 response");
        assert_eq!(api_resp.status(), StatusCode::UNAUTHORIZED);

        let Json(status_val) = get_savings_only_status_api(State(state), headers)
            .await
            .expect("unauthenticated status handler should return guest JSON");
        assert_eq!(status_val["authenticated"], false);
        assert_eq!(status_val["enabled"], false);
        assert_eq!(status_val["potPence"], 0);
        assert_eq!(status_val["monthlyBurnPence"], 0);
    }

    #[test]
    fn test_compute_runway_milestones_and_account_balance_links() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();

        // 2.5 months (£2,500 pot, £1,000 burn) -> £500 more for 3 months, £1,500 more for 4 months
        let proj = compute_runway_projection(
            Pence::from_pounds_f64(2500.0),
            Pence::from_pounds_f64(1000.0),
            today,
        );
        let ms = compute_runway_milestones(&proj).expect("milestones should exist");
        assert_eq!(ms[0].target_months, 3);
        assert_eq!(ms[0].extra_needed, Pence::from_pounds_f64(500.0));
        assert_eq!(format_runway_milestone(&ms[0]), "£500.00 more for 3 months");
        assert_eq!(ms[1].target_months, 4);
        assert_eq!(ms[1].extra_needed, Pence::from_pounds_f64(1500.0));
        assert_eq!(format_runway_milestone(&ms[1]), "£1500.00 more for 4 months");

        // Depleted pot (£0 pot, £1,000 burn) -> £1,000 more for 1 month (singular), £2,000 more for 2 months
        let depleted = compute_runway_projection(Pence::ZERO, Pence::from_pounds_f64(1000.0), today);
        let dms = compute_runway_milestones(&depleted).expect("depleted should still show milestones");
        assert_eq!(format_runway_milestone(&dms[0]), "£1000.00 more for 1 month");
        assert_eq!(format_runway_milestone(&dms[1]), "£2000.00 more for 2 months");

        // Zero burn -> None
        let no_burn = compute_runway_projection(Pence::from_pounds_f64(5000.0), Pence::ZERO, today);
        assert!(compute_runway_milestones(&no_burn).is_none());

        // Template renders milestones and /myBalances?accountId=<id> links for both desktop & mobile
        let tmpl = SavingsOnlyTemplate {
            is_living_off_savings: false,
            nominal_payday: 25,
            anchored_payday_display: "24 Dec 2026".to_string(),
            today_iso: "2026-12-02".to_string(),
            pot: Pence::from_pounds_f64(2500.0),
            recurring_outgoings: Pence::from_pounds_f64(500.0),
            yearly_bills_reserve: Pence::from_pounds_f64(283.33),
            spending_plan_total: Pence::from_pounds_f64(216.67),
            monthly_burn: Pence::from_pounds_f64(1000.0),
            runway: proj,
            plan_options: vec![],
            selected_plan_key: "gruelling".to_string(),
            included_accounts: vec![SavingsOnlyAccountDto {
                id: 77,
                name: "Rainy Day Saver".to_string(),
                nickname: None,
                latest_balance: Pence::from_pounds_f64(2500.0),
                latest_balance_timestamp: Some(1_700_000_000),
                time_ago: "1d ago".to_string(),
                excluded_reason: None,
            }],
            excluded_accounts: vec![],
        };
        let html = tmpl.render().expect("template should render");
        assert!(html.contains("£500.00 more for 3 months"));
        assert!(html.contains("£1500.00 more for 4 months"));
        let bal_link_count = html.matches("href=\"/myBalances?accountId=77\"").count();
        assert_eq!(bal_link_count, 2, "expected both desktop and mobile balance links to select accountId=77");
    }
}
