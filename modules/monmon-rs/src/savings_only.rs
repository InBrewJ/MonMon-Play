use crate::money::Pence;
use chrono::{Datelike, Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use std::collections::HashSet;

#[allow(dead_code)]
pub const GRUELLING_TOTAL_PENCE: i64 = 21667;

#[allow(dead_code)]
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

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunwayStatus {
    Ok,
    Depleted,
    NoBurn,
}

#[allow(dead_code)]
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

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSavingsAccount {
    pub id: i64,
    pub name: String,
    pub nickname: Option<String>,
    pub account_type: String,
    pub latest_balance: Pence,
    pub latest_balance_timestamp: Option<i64>,
}

#[allow(dead_code)]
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

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendingPlanOptionDto {
    pub key: String,
    pub name: String,
    pub total: Pence,
    pub sections: Vec<(String, Pence, Option<i64>)>,
    pub source: String,
}

#[allow(dead_code)]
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
#[allow(dead_code)]
pub fn clamp_payday(day: i32) -> i32 {
    day.clamp(1, 31)
}

/// Normalizes a spending plan selector key (`"active_pot"`, `"gruelling"`, or `"custom:<positive_i64>"`).
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
pub async fn load_living_off_savings_settings(
    pool: &PgPool,
    user_id: &str,
) -> LivingOffSavingsSettings {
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
    .bind(user_id)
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
#[allow(dead_code)]
pub async fn save_living_off_savings_settings(
    pool: &PgPool,
    user_id: &str,
    settings: &LivingOffSavingsSettings,
) -> Result<(), sqlx::Error> {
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
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Queries non-archived `SHORT_TERM_SAVINGS` accounts with PostgreSQL `LATERAL` latest balances
/// and filters out accounts earmarked for Yearly Bills Reserve or the active Monthly Pot.
#[allow(dead_code)]
pub async fn load_savings_only_accounts(
    pool: &PgPool,
    user_id: &str,
) -> Result<(Vec<SavingsOnlyAccountDto>, Vec<SavingsOnlyAccountDto>, Pence), sqlx::Error> {
    let resolved = crate::spog::resolve_user_id(pool, user_id).await;

    let account_rows = sqlx::query(
        r#"
        SELECT
            a.id,
            a.name,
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
            ORDER BY (CASE WHEN timestamp > 100000000000 THEN timestamp / 1000 ELSE timestamp END) DESC NULLS LAST, id DESC
            LIMIT 1
        ) b ON true
        WHERE COALESCE(a.user_id, a.userid, a."userId") = $1
          AND (a.archived IS NULL OR a.archived = false)
          AND UPPER(a.type) = 'SHORT_TERM_SAVINGS'
        ORDER BY a.name ASC, a.id ASC
        "#,
    )
    .bind(&resolved)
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
}
