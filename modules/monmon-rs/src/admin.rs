use askama::Template;
use axum::{
    extract::{Form, Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::Datelike;
use serde::Deserialize;
use std::sync::Arc;

use crate::AppState;
use crate::pot::get_user_id_from_headers_or_default;
use crate::spog::resolve_user_id;

#[derive(Debug, sqlx::FromRow, serde::Serialize)]
pub struct UserAccessRow {
    pub id: i64,
    pub userid: String,
    pub username: Option<String>,
    pub email: Option<String>,
    pub status: String,
    pub createdat: chrono::NaiveDateTime,
    pub approvedat: Option<chrono::NaiveDateTime>,
    pub approvedby: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemmonCategoryStats {
    pub name: String,
    pub display_name: String,
    pub count: usize,
    pub ttl_seconds: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemmonItemStats {
    pub category: String,
    pub user_masked: String,
    pub age_seconds: u64,
    pub ttl_remaining_seconds: u64,
    pub char_count: usize,
    pub timestamp_millis: i64,
}

impl MemmonItemStats {
    pub fn age_formatted(&self) -> String {
        format_duration_short(self.age_seconds)
    }

    pub fn ttl_remaining_formatted(&self) -> String {
        format_duration_short(self.ttl_remaining_seconds)
    }

    pub fn category_label(&self) -> &'static str {
        match self.category.as_str() {
            "spog" => "SPOG Overview",
            "outgoings" => "Outgoings Audit",
            "networth" => "Net Worth Radar",
            _ => "AI Advice",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemmonStats {
    pub service: String,
    pub version: String,
    pub uptime_seconds: u64,
    pub total_entries: usize,
    pub categories: Vec<MemmonCategoryStats>,
    pub items: Vec<MemmonItemStats>,
}

impl MemmonStats {
    pub fn uptime_formatted(&self) -> String {
        format_duration_short(self.uptime_seconds)
    }
}

pub fn format_duration_short(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        let mins = secs / 60;
        let rem_s = secs % 60;
        format!("{mins}m {rem_s}s")
    } else if secs < 86400 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        format!("{hours}h {mins}m")
    } else {
        let days = secs / 86400;
        let hours = (secs % 86400) / 3600;
        format!("{days}d {hours}h")
    }
}

pub async fn fetch_memmon_stats() -> Option<MemmonStats> {
    let memmon_base = crate::ed::get_memmon_url();
    let url = format!("{}/api/cache/stats", memmon_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(800))
        .build()
        .ok()?;

    let resp = client.get(&url).send().await.ok()?;
    if resp.status().is_success() {
        resp.json::<MemmonStats>().await.ok()
    } else {
        None
    }
}

#[derive(Template)]
#[template(path = "settings.html")]
pub struct SettingsTemplate {
    pub pending_users: Vec<UserAccessRow>,
    pub approved_users: Vec<UserAccessRow>,
    pub region: String,
    pub birth_month: Option<i32>,
    pub birth_year: Option<i32>,
    pub age: Option<i32>,
    #[allow(dead_code)]
    pub bank_holidays: Vec<crate::anchoring::BankHolidayEvent>,
    pub all_bank_holidays_json: String,
    pub max_year: String,
    pub build_commit: String,
    pub build_number: String,
    pub build_timestamp: String,
    pub memmon_stats: Option<MemmonStats>,
    pub living_off_savings: crate::savings_only::LivingOffSavingsSettings,
    pub living_off_savings_anchored_preview: String,
    pub spending_plan_options: Vec<crate::savings_only::SpendingPlanOptionDto>,
    pub savings_only_pot_formatted: String,
    pub savings_only_runway_summary: String,
}

#[derive(Template)]
#[template(path = "waitinglist.html")]
pub struct WaitingListTemplate {
    pub status: String,
    pub username: String,
    pub userid: String,
}

#[derive(Deserialize)]
pub struct SettingsForm {
    pub region: Option<String>,
    pub age: Option<String>,
    #[serde(alias = "birthMonth")]
    pub birth_month: Option<String>,
    #[serde(alias = "birthYear")]
    pub birth_year: Option<String>,
}

#[derive(Deserialize)]
pub struct LivingOffSavingsForm {
    pub living_off_savings: Option<String>,
    pub living_off_savings_payday: Option<String>,
    pub living_off_savings_plan_key: Option<String>,
}

/// Parses and validates the `/settings/livingOffSavings` form payload into `LivingOffSavingsSettings`.
pub fn parse_living_off_savings_form(
    form: &LivingOffSavingsForm,
) -> crate::savings_only::LivingOffSavingsSettings {
    let enabled = form
        .living_off_savings
        .as_deref()
        .map(str::trim)
        .map(|v| {
            v.eq_ignore_ascii_case("on")
                || v.eq_ignore_ascii_case("true")
                || v == "1"
                || v.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false);

    let raw_payday = form
        .living_off_savings_payday
        .as_deref()
        .map(str::trim)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1);
    let payday = crate::savings_only::clamp_payday(raw_payday);

    let plan_key = crate::savings_only::normalize_plan_key(
        form.living_off_savings_plan_key.as_deref(),
    );

    crate::savings_only::LivingOffSavingsSettings {
        enabled,
        payday,
        plan_key,
    }
}

/// Formats a concise one-line runway summary for the `/settings` Living off Savings card.
pub fn format_living_off_savings_runway_summary(
    runway: &crate::savings_only::RunwayProjection,
) -> String {
    match runway.status {
        crate::savings_only::RunwayStatus::Ok => format!(
            "{} ({})",
            crate::savings_only::format_runway_months_days(runway),
            crate::savings_only::format_runway_end_date(runway)
        ),
        crate::savings_only::RunwayStatus::Depleted => {
            crate::savings_only::format_runway_end_date(runway)
        }
        crate::savings_only::RunwayStatus::NoBurn => {
            crate::savings_only::format_runway_months_days(runway)
        }
    }
}

pub fn parse_age_input(raw: Option<&str>) -> Option<i32> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: i32 = trimmed.parse().ok()?;
    if (16..=120).contains(&parsed) {
        Some(parsed)
    } else {
        None
    }
}

pub fn parse_birth_month_input(raw: Option<&str>) -> Option<i32> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: i32 = trimmed.parse().ok()?;
    if (1..=12).contains(&parsed) {
        Some(parsed)
    } else {
        None
    }
}

pub fn parse_birth_year_input(raw: Option<&str>) -> Option<i32> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: i32 = trimmed.parse().ok()?;
    if (1900..=2100).contains(&parsed) {
        Some(parsed)
    } else {
        None
    }
}

pub fn calculate_age_from_birth_month_year(
    birth_month: Option<i32>,
    birth_year: Option<i32>,
    today: chrono::NaiveDate,
) -> Option<i32> {
    let bm = birth_month?;
    let by = birth_year?;
    if !(1..=12).contains(&bm) || !(1900..=2100).contains(&by) {
        return None;
    }
    let mut years = today.year() - by;
    if (today.month() as i32) < bm {
        years -= 1;
    }
    if (1..=120).contains(&years) {
        Some(years)
    } else {
        None
    }
}

pub async fn get_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Html<String>, (StatusCode, String)> {
    let raw_uid = get_user_id_from_headers_or_default(&headers, None);
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let (today, is_time_travel) = crate::time_travel::get_effective_date(&headers);

    let (region, birth_month, birth_year, legacy_age) = sqlx::query_as::<_, (Option<String>, Option<i32>, Option<i32>, Option<i32>)>(
        "SELECT region, birth_month, birth_year, age FROM user_access WHERE (userid = $1 OR user_id = $1 OR username = $1) LIMIT 1",
    )
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None)
    .map(|(r, bm, by, a)| (r.unwrap_or_else(|| "UK".to_string()), bm, by, a))
    .unwrap_or_else(|| ("UK".to_string(), None, None, None));

    let age = calculate_age_from_birth_month_year(birth_month, birth_year, today).or(legacy_age);

    let pending_users = sqlx::query_as::<_, UserAccessRow>(
        "SELECT id, userid, username, email, status, createdat, approvedat, approvedby 
         FROM user_access 
         WHERE status = 'PENDING' 
         ORDER BY createdat DESC",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let approved_users = sqlx::query_as::<_, UserAccessRow>(
        "SELECT id, userid, username, email, status, createdat, approvedat, approvedby 
         FROM user_access 
         WHERE status = 'APPROVED' 
         ORDER BY createdat DESC",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let bank_holidays = crate::anchoring::get_bank_holidays_for_region(&region);
    let max_year = bank_holidays.last().and_then(|e| e.date.split('-').next()).unwrap_or("2030").to_string();
    let all_bank_holidays_json = serde_json::to_string(crate::anchoring::get_all_bank_holidays()).unwrap_or_default();
    let memmon_stats = fetch_memmon_stats().await;

    let (
        living_off_savings,
        spending_plan_options,
        savings_only_pot_formatted,
        savings_only_runway_summary,
    ) = match crate::savings_only::load_savings_only_snapshot(
        &state.pool,
        &user_id,
        None,
        today,
        is_time_travel,
    )
    .await
    {
        Ok(snap) => (
            snap.settings,
            snap.plan_options,
            format!("£{}", snap.pot),
            format_living_off_savings_runway_summary(&snap.runway),
        ),
        Err(_) => {
            let settings =
                crate::savings_only::load_living_off_savings_settings(&state.pool, &user_id).await;
            let opts = crate::savings_only::load_spending_plan_options(&state.pool, &user_id)
                .await
                .unwrap_or_default();
            (
                settings,
                opts,
                "£0.00".to_string(),
                "Unavailable".to_string(),
            )
        }
    };
    let living_off_savings_anchored_preview =
        crate::anchoring::find_next_payday_date(today, living_off_savings.payday)
            .format("%-d %b %Y")
            .to_string();

    let tmpl = SettingsTemplate {
        pending_users,
        approved_users,
        region,
        birth_month,
        birth_year,
        age,
        bank_holidays,
        all_bank_holidays_json,
        max_year,
        build_commit: crate::BUILD_COMMIT.to_string(),
        build_number: crate::BUILD_NUMBER.to_string(),
        build_timestamp: crate::BUILD_TIMESTAMP.to_string(),
        memmon_stats,
        living_off_savings,
        living_off_savings_anchored_preview,
        spending_plan_options,
        savings_only_pot_formatted,
        savings_only_runway_summary,
    };

    tmpl.render()
        .map(Html)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn post_living_off_savings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(form): Form<LivingOffSavingsForm>,
) -> Result<Response, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers) {
        return Ok(crate::landing::auth_redirect(Some("/settings"))
            .await
            .into_response());
    }
    let raw_uid = get_user_id_from_headers_or_default(&headers, None);
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let settings = parse_living_off_savings_form(&form);
    crate::savings_only::save_living_off_savings_settings(&state.pool, &user_id, &settings)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    crate::ed::clear_ed_cache(&user_id);
    Ok(Redirect::to("/settings#living-off-savings-card").into_response())
}

pub async fn post_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> Redirect {
    let raw_uid = get_user_id_from_headers_or_default(&headers, None);
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;
    let (today, _) = crate::time_travel::get_effective_date(&headers);
    if let Some(r) = form.region {
        let region = match r.to_uppercase().as_str() {
            "SCOTLAND" => "SCOTLAND",
            "NI" | "NORTHERN IRELAND" => "NI",
            _ => "UK",
        };
        let _ = sqlx::query(
            "UPDATE user_access SET region = $1, updated_at = NOW() WHERE (userid = $2 OR user_id = $2 OR username = $2)",
        )
        .bind(region)
        .bind(&user_id)
        .execute(&state.pool)
        .await;
    }
    if form.birth_month.is_some() || form.birth_year.is_some() {
        let bm = parse_birth_month_input(form.birth_month.as_deref());
        let by = parse_birth_year_input(form.birth_year.as_deref());
        let computed_age = calculate_age_from_birth_month_year(bm, by, today);
        let _ = sqlx::query(
            "UPDATE user_access SET birth_month = $1, birth_year = $2, age = $3, updated_at = NOW() WHERE (userid = $4 OR user_id = $4 OR username = $4)",
        )
        .bind(bm)
        .bind(by)
        .bind(computed_age)
        .bind(&user_id)
        .execute(&state.pool)
        .await;
    } else if form.age.is_some() {
        let parsed_age = parse_age_input(form.age.as_deref());
        let _ = sqlx::query(
            "UPDATE user_access SET age = $1, updated_at = NOW() WHERE (userid = $2 OR user_id = $2 OR username = $2)",
        )
        .bind(parsed_age)
        .bind(&user_id)
        .execute(&state.pool)
        .await;
    }
    crate::ed::clear_ed_cache(&user_id);
    Redirect::to("/settings")
}

pub async fn approve_user_handler(
    Path(id): Path<i64>,
    State(state): State<Arc<AppState>>,
) -> Result<Redirect, (StatusCode, String)> {
    sqlx::query(
        "UPDATE user_access 
         SET status = 'APPROVED', approvedat = NOW(), approvedby = 'admin', updated_at = NOW() 
         WHERE id = $1",
    )
    .bind(id)
    .execute(&state.pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Redirect::to("/settings"))
}

pub async fn reject_user_handler(
    Path(id): Path<i64>,
    State(state): State<Arc<AppState>>,
) -> Result<Redirect, (StatusCode, String)> {
    sqlx::query(
        "UPDATE user_access 
         SET status = 'REJECTED', updated_at = NOW() 
         WHERE id = $1",
    )
    .bind(id)
    .execute(&state.pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Redirect::to("/settings"))
}

pub async fn get_waiting_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let raw_uid = get_user_id_from_headers_or_default(&headers, None);
    let user_id = resolve_user_id(&state.pool, &raw_uid).await;

    let user = sqlx::query_as::<_, UserAccessRow>(
        r#"
        SELECT id, userid, username, email, status, createdat, approvedat, approvedby 
        FROM user_access 
        WHERE userid = $1 
           OR userid = $2
           OR (username IS NOT NULL AND LOWER(username) = LOWER($1))
           OR (email IS NOT NULL AND LOWER(email) = LOWER($1))
        ORDER BY CASE WHEN status = 'APPROVED' THEN 1 ELSE 2 END, id ASC
        LIMIT 1
        "#,
    )
    .bind(&raw_uid)
    .bind(&user_id)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);

    if let Some(ref u) = user {
        if u.status == "APPROVED" {
            return Ok(Redirect::to("/spog").into_response());
        }
    }

    let tmpl = WaitingListTemplate {
        status: user.as_ref().map(|u| u.status.clone()).unwrap_or_else(|| "PENDING".to_string()),
        username: user.as_ref().and_then(|u| u.username.clone()).unwrap_or_else(|| raw_uid.clone()),
        userid: user.as_ref().map(|u| u.userid.clone()).unwrap_or_else(|| raw_uid),
    };

    tmpl.render()
        .map(|h| Html(h).into_response())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_waiting_list_template_renders_pending() {
        let tmpl = WaitingListTemplate {
            status: "PENDING".to_string(),
            username: "newuser".to_string(),
            userid: "usr_12345".to_string(),
        };
        let rendered = tmpl.render().expect("Failed to render waiting list template");
        assert!(rendered.contains("Pending Administrator Approval"));
        assert!(rendered.contains("newuser"));
        assert!(rendered.contains("usr_12345"));
        assert!(rendered.contains("/logout"));
    }

    #[test]
    fn test_waiting_list_template_renders_rejected() {
        let tmpl = WaitingListTemplate {
            status: "REJECTED".to_string(),
            username: "blockeduser".to_string(),
            userid: "usr_67890".to_string(),
        };
        let rendered = tmpl.render().expect("Failed to render waiting list template");
        assert!(rendered.contains("Access Request Not Approved"));
        assert!(rendered.contains("blockeduser"));
        assert!(rendered.contains("/logout"));
    }

    #[test]
    fn test_parse_age_input() {
        assert_eq!(parse_age_input(Some("42")), Some(42));
        assert_eq!(parse_age_input(Some(" 57 ")), Some(57));
        assert_eq!(parse_age_input(Some("")), None);
        assert_eq!(parse_age_input(Some("0")), None);
        assert_eq!(parse_age_input(Some("-5")), None);
        assert_eq!(parse_age_input(Some("150")), None);
        assert_eq!(parse_age_input(None), None);
    }

    #[test]
    fn test_calculate_age_from_birth_month_year() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        // Birthday already reached this year (May 1984 -> 42 in Nov 2026)
        assert_eq!(calculate_age_from_birth_month_year(Some(5), Some(1984), today), Some(42));
        // Birthday is this month (Nov 1984 -> 42 in Nov 2026)
        assert_eq!(calculate_age_from_birth_month_year(Some(11), Some(1984), today), Some(42));
        // Birthday not yet reached this year (Dec 1984 -> 41 in Nov 2026)
        assert_eq!(calculate_age_from_birth_month_year(Some(12), Some(1984), today), Some(41));
        // Missing or out of range returns None
        assert_eq!(calculate_age_from_birth_month_year(None, Some(1984), today), None);
        assert_eq!(calculate_age_from_birth_month_year(Some(5), None, today), None);
        assert_eq!(calculate_age_from_birth_month_year(Some(13), Some(1984), today), None);
    }

    #[test]
    fn test_parse_living_off_savings_form() {
        let on_form = LivingOffSavingsForm {
            living_off_savings: Some("on".to_string()),
            living_off_savings_payday: Some("31".to_string()),
            living_off_savings_plan_key: Some("custom:12".to_string()),
        };
        let parsed_on = parse_living_off_savings_form(&on_form);
        assert!(parsed_on.enabled);
        assert_eq!(parsed_on.payday, 31);
        assert_eq!(parsed_on.plan_key, "custom:12");

        let true_form = LivingOffSavingsForm {
            living_off_savings: Some("true".to_string()),
            living_off_savings_payday: Some("0".to_string()),
            living_off_savings_plan_key: Some("gruelling".to_string()),
        };
        let parsed_true = parse_living_off_savings_form(&true_form);
        assert!(parsed_true.enabled);
        assert_eq!(parsed_true.payday, 1);
        assert_eq!(parsed_true.plan_key, "gruelling");

        let off_clamped_form = LivingOffSavingsForm {
            living_off_savings: None,
            living_off_savings_payday: Some("99".to_string()),
            living_off_savings_plan_key: Some("invalid".to_string()),
        };
        let parsed_off = parse_living_off_savings_form(&off_clamped_form);
        assert!(!parsed_off.enabled);
        assert_eq!(parsed_off.payday, 31);
        assert_eq!(parsed_off.plan_key, "active_pot");

        let invalid_payday_form = LivingOffSavingsForm {
            living_off_savings: None,
            living_off_savings_payday: Some("abc".to_string()),
            living_off_savings_plan_key: None,
        };
        let parsed_invalid = parse_living_off_savings_form(&invalid_payday_form);
        assert!(!parsed_invalid.enabled);
        assert_eq!(parsed_invalid.payday, 1);
        assert_eq!(parsed_invalid.plan_key, "active_pot");

        let missing_payday_form = LivingOffSavingsForm {
            living_off_savings: Some("false".to_string()),
            living_off_savings_payday: None,
            living_off_savings_plan_key: Some("  custom:7  ".to_string()),
        };
        let parsed_missing = parse_living_off_savings_form(&missing_payday_form);
        assert!(!parsed_missing.enabled);
        assert_eq!(parsed_missing.payday, 1);
        assert_eq!(parsed_missing.plan_key, "custom:7");
    }

    #[test]
    fn test_settings_template_renders_living_off_savings_card() {
        let make_template = |enabled: bool| SettingsTemplate {
            pending_users: vec![],
            approved_users: vec![],
            region: "UK".to_string(),
            birth_month: Some(5),
            birth_year: Some(1984),
            age: Some(42),
            bank_holidays: vec![],
            all_bank_holidays_json: "{}".to_string(),
            max_year: "2030".to_string(),
            build_commit: "abc1234".to_string(),
            build_number: "1".to_string(),
            build_timestamp: "2026-12-02".to_string(),
            memmon_stats: None,
            living_off_savings: crate::savings_only::LivingOffSavingsSettings {
                enabled,
                payday: 25,
                plan_key: "gruelling".to_string(),
            },
            living_off_savings_anchored_preview: "24 Dec 2026".to_string(),
            spending_plan_options: vec![
                crate::savings_only::SpendingPlanOptionDto {
                    key: "active_pot".to_string(),
                    name: "Monthly Pot".to_string(),
                    total: crate::money::Pence::from_pence(50_000),
                    sections: vec![],
                    source: "active_pot".to_string(),
                },
                crate::savings_only::SpendingPlanOptionDto {
                    key: "gruelling".to_string(),
                    name: "Gruelling".to_string(),
                    total: crate::money::Pence::from_pence(21_667),
                    sections: vec![],
                    source: "builtin".to_string(),
                },
            ],
            savings_only_pot_formatted: "£12000.00".to_string(),
            savings_only_runway_summary: "6 months, 0 days (Est. until 2 Jun 2027)".to_string(),
        };

        let active_html = make_template(true)
            .render()
            .expect("Active SettingsTemplate should render");
        assert!(active_html.contains("id=\"living-off-savings\""));
        assert!(active_html.contains("id=\"living-off-savings-card\""));
        assert!(active_html.contains("action=\"/settings/livingOffSavings\""));
        assert!(active_html.contains("id=\"living-off-savings-toggle\""));
        assert!(active_html.contains("id=\"living-off-savings-payday\""));
        assert!(active_html.contains("id=\"living-off-savings-plan-key\""));
        assert!(active_html.contains("ACTIVE"));
        assert!(active_html.contains("24 Dec 2026"));
        assert!(active_html.contains("£12000.00"));
        assert!(active_html.contains("href=\"/savingsOnly\""));
        assert!(active_html.contains("monmon_los_status_"));
        assert!(active_html.contains("MonMonLivingOffSavingsBanner"));
        assert!(active_html.contains("value=\"gruelling\" selected"));

        let off_html = make_template(false)
            .render()
            .expect("Inactive SettingsTemplate should render");
        assert!(off_html.contains("OFF"));
        assert!(!off_html.contains("id=\"living-off-savings-toggle\"\n                               name=\"living_off_savings\"\n                               value=\"on\"\n                               checked"));
    }

    #[tokio::test]
    async fn test_post_living_off_savings_requires_auth() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://postgres:postgres@127.0.0.1:5434/monmon")
            .expect("lazy pool URL should parse");
        let state = Arc::new(AppState { pool });
        let headers = HeaderMap::new();
        let form = LivingOffSavingsForm {
            living_off_savings: Some("on".to_string()),
            living_off_savings_payday: Some("10".to_string()),
            living_off_savings_plan_key: Some("gruelling".to_string()),
        };

        let resp = post_living_off_savings(State(state), headers, Form(form))
            .await
            .expect("unauthenticated POST should redirect rather than touch DB");
        assert!(resp.status().is_redirection());
        let loc = resp
            .headers()
            .get(axum::http::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(loc, "/login?return_to=%2Fsettings");
    }
}
