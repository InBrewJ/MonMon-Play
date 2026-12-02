use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use crate::AppState;
use crate::models::{Account, Outgoing};
use crate::net_worth::NetWorthDto;
use crate::spog::{resolve_user_id, SpogMetrics};

#[derive(Debug, Deserialize)]
pub struct EdQuery {
    #[serde(alias = "userId")]
    pub user_id: Option<String>,
    pub force: Option<bool>,
}

impl EdQuery {
    #[allow(dead_code)]
    pub fn get_user_id(&self) -> String {
        self.user_id.clone().unwrap_or_else(|| "demo".to_string())
    }
}

/// Extracts the signed in user ID or username from request cookies.
/// Ensures that authenticated users are always resolved strictly to their own identity.
/// To eliminate BOLA/IDOR vulnerabilities:
/// - Authenticated sessions strictly use the session user's credentials (query params cannot spoof other users).
/// - Unauthenticated requests are strictly locked to "demo" only (arbitrary userId query params are rejected).
pub fn extract_signed_in_user_or_default(headers: &HeaderMap, query_uid: Option<&str>) -> String {
    // 1. If signed in via cookie, ALWAYS prioritize the signed-in user's credentials
    if let Some(cookie_hdr) = headers.get(axum::http::header::COOKIE) {
        if let Ok(cookie_str) = cookie_hdr.to_str() {
            for part in cookie_str.split(';') {
                let part = part.trim();
                if let Some(val) = part.strip_prefix("user_id=") {
                    let v = val.trim();
                    if !v.is_empty() && v != "demo" {
                        return v.to_string();
                    }
                }
                if let Some(val) = part.strip_prefix("monmon_session=") {
                    let v = val.trim();
                    if !v.is_empty() && v != "authenticated" && v != "demo" {
                        return v.to_string();
                    }
                }
            }
        }
    }

    // 2. Unauthenticated requests are strictly restricted to "demo".
    // Even if an unauthenticated caller passes ?userId=<victim_id>, it will NEVER be honored.
    if let Some(uid) = query_uid {
        let trimmed = uid.trim();
        if trimmed.eq_ignore_ascii_case("demo") {
            return "demo".to_string();
        }
    }

    // 3. Fall back to any cookie (including demo if that's what's in cookie)
    if let Some(cookie_hdr) = headers.get(axum::http::header::COOKIE) {
        if let Ok(cookie_str) = cookie_hdr.to_str() {
            for part in cookie_str.split(';') {
                let part = part.trim();
                if let Some(val) = part.strip_prefix("user_id=") {
                    let v = val.trim();
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
                if let Some(val) = part.strip_prefix("monmon_session=") {
                    let v = val.trim();
                    if !v.is_empty() && v != "authenticated" {
                        return v.to_string();
                    }
                }
            }
        }
    }

    "demo".to_string()
}

#[derive(Debug, Serialize)]
pub struct EdSaysResponse {
    #[serde(rename = "edSays")]
    pub ed_says: String,
    pub configured: bool,
    #[serde(rename = "lastSpoke", skip_serializing_if = "Option::is_none")]
    pub last_spoke: Option<i64>,
}

#[derive(Clone)]
struct CacheEntry {
    text: String,
    fingerprint: u64,
    timestamp_millis: i64,
    created_at: Instant,
}

static SPOG_CACHE: LazyLock<RwLock<HashMap<String, CacheEntry>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static OUTGOINGS_CACHE: LazyLock<RwLock<HashMap<String, CacheEntry>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static NETWORTH_CACHE: LazyLock<RwLock<HashMap<String, CacheEntry>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Use-case specific TTLs for Ed AI advice:
/// - SPOG: 1 day OR if any financial metric / balance changes
/// - Outgoings: 1 week OR if any outgoing / commitment changes
/// - Net Worth: 1 month OR if any asset, debt, or portfolio figure changes
pub const SPOG_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60); // 1 day
pub const OUTGOINGS_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60); // 1 week
pub const NETWORTH_CACHE_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60); // 1 month (30 days)

#[allow(dead_code)]
pub fn compute_fingerprint(data: &str) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

/// Compute a hash fingerprint covering both the system prompt instructions and the user/context prompt.
/// Any change to either the AI prompt wording or the underlying financial data will alter the fingerprint,
/// automatically invalidating cached advice.
pub fn compute_prompt_fingerprint(system_prompt: &str, user_prompt: &str) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    system_prompt.hash(&mut hasher);
    user_prompt.hash(&mut hasher);
    hasher.finish()
}

#[allow(dead_code)]
pub fn clear_ed_cache(user_id: &str) {
    if let Ok(mut cache) = SPOG_CACHE.write() {
        cache.remove(user_id);
    }
    if let Ok(mut cache) = OUTGOINGS_CACHE.write() {
        cache.remove(user_id);
    }
    if let Ok(mut cache) = NETWORTH_CACHE.write() {
        cache.remove(user_id);
    }

    let uid = user_id.to_string();
    tokio::spawn(async move {
        let memmon_base = get_memmon_url();
        let url = format!(
            "{}/api/cache/{}",
            memmon_base.trim_end_matches('/'),
            urlencoding::encode(&uid)
        );
        if let Ok(client) = reqwest::Client::builder().timeout(Duration::from_millis(500)).build() {
            let _ = client.delete(&url).send().await;
        }
    });
}

pub fn get_memmon_url() -> String {
    std::env::var("MEMMON_URL").unwrap_or_else(|_| "http://127.0.0.1:9006".to_string())
}

#[derive(Deserialize)]
struct MemmonCacheLookup {
    hit: bool,
    text: Option<String>,
    timestamp_millis: Option<i64>,
}

/// Query MemMon in-memory cache buffer over local network.
/// Shifts cache and TTL evaluation to MemMon. Falls back gracefully to local in-memory cache if MemMon is offline.
pub async fn fetch_cached_ed_advice(
    category: &str,
    user_id: &str,
    fingerprint: u64,
) -> Option<(String, i64)> {
    let memmon_base = get_memmon_url();
    let url = format!(
        "{}/api/cache/{}/{}?fingerprint={}",
        memmon_base.trim_end_matches('/'),
        category,
        urlencoding::encode(user_id),
        fingerprint
    );

    if let Ok(client) = reqwest::Client::builder().timeout(Duration::from_millis(500)).build() {
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(lookup) = resp.json::<MemmonCacheLookup>().await {
                    if lookup.hit {
                        if let (Some(text), Some(ts)) = (lookup.text, lookup.timestamp_millis) {
                            return Some((text, ts));
                        }
                    } else {
                        // MemMon responded with a definitive cache miss or TTL expired
                        return None;
                    }
                }
            }
        }
    }

    // Local in-memory fallback if MemMon is unreachable (e.g. offline during tests/isolated run)
    match category {
        "spog" => {
            if let Ok(cache) = SPOG_CACHE.read() {
                if let Some(entry) = cache.get(user_id) {
                    if entry.created_at.elapsed() < SPOG_CACHE_TTL && entry.fingerprint == fingerprint {
                        return Some((entry.text.clone(), entry.timestamp_millis));
                    }
                }
            }
        }
        "outgoings" => {
            if let Ok(cache) = OUTGOINGS_CACHE.read() {
                if let Some(entry) = cache.get(user_id) {
                    if entry.created_at.elapsed() < OUTGOINGS_CACHE_TTL && entry.fingerprint == fingerprint {
                        return Some((entry.text.clone(), entry.timestamp_millis));
                    }
                }
            }
        }
        "networth" => {
            if let Ok(cache) = NETWORTH_CACHE.read() {
                if let Some(entry) = cache.get(user_id) {
                    if entry.created_at.elapsed() < NETWORTH_CACHE_TTL && entry.fingerprint == fingerprint {
                        return Some((entry.text.clone(), entry.timestamp_millis));
                    }
                }
            }
        }
        _ => {}
    }

    None
}

/// Store fresh AI advice in MemMon cache service (and replicate to local cache fallback).
pub async fn save_cached_ed_advice(
    category: &str,
    user_id: &str,
    fingerprint: u64,
    text: &str,
    timestamp_millis: i64,
) {
    // 1. Replicate to local fallback cache
    match category {
        "spog" => {
            if let Ok(mut cache) = SPOG_CACHE.write() {
                cache.insert(
                    user_id.to_string(),
                    CacheEntry {
                        text: text.to_string(),
                        fingerprint,
                        timestamp_millis,
                        created_at: Instant::now(),
                    },
                );
            }
        }
        "outgoings" => {
            if let Ok(mut cache) = OUTGOINGS_CACHE.write() {
                cache.insert(
                    user_id.to_string(),
                    CacheEntry {
                        text: text.to_string(),
                        fingerprint,
                        timestamp_millis,
                        created_at: Instant::now(),
                    },
                );
            }
        }
        "networth" => {
            if let Ok(mut cache) = NETWORTH_CACHE.write() {
                cache.insert(
                    user_id.to_string(),
                    CacheEntry {
                        text: text.to_string(),
                        fingerprint,
                        timestamp_millis,
                        created_at: Instant::now(),
                    },
                );
            }
        }
        _ => {}
    }

    // 2. Persist in MemMon service
    let memmon_base = get_memmon_url();
    let url = format!(
        "{}/api/cache/{}/{}",
        memmon_base.trim_end_matches('/'),
        category,
        urlencoding::encode(user_id)
    );
    let payload = serde_json::json!({
        "text": text,
        "fingerprint": fingerprint,
        "timestamp_millis": timestamp_millis,
    });

    if let Ok(client) = reqwest::Client::builder().timeout(Duration::from_millis(500)).build() {
        let _ = client.post(&url).json(&payload).send().await;
    }
}

fn is_mistral_configured() -> bool {
    std::env::var("MISTRAL_API_KEY")
        .map(|k| !k.trim().is_empty())
        .unwrap_or(false)
}

fn get_mistral_model() -> String {
    std::env::var("MISTRAL_MODEL").unwrap_or_else(|_| "mistral-small-latest".to_string())
}

/// Call Mistral chat completions API asynchronously
async fn call_mistral(
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
) -> Result<String, String> {
    let api_key = match std::env::var("MISTRAL_API_KEY") {
        Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
        _ => return Err("MISTRAL_API_KEY environment variable is not set or empty".to_string()),
    };
    let model = get_mistral_model();

    let payload = serde_json::json!({
        "model": model,
        "temperature": 0.7,
        "max_tokens": max_tokens,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
    {
        Ok(c) => c,
        Err(e) => return Err(format!("Failed to build HTTP client: {e}")),
    };

    tracing::info!(
        "Calling Mistral AI (model: {}) for Ed advice at https://api.mistral.ai/v1/chat/completions",
        model
    );

    let res = client
        .post("https://api.mistral.ai/v1/chat/completions")
        .bearer_auth(api_key)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Mistral request failed: {e}"))?;

    let status = res.status();
    if !status.is_success() {
        let err_body = res.text().await.unwrap_or_default();
        tracing::warn!("Mistral API returned error status {}: {}", status, err_body);
        if status.as_u16() == 401 {
            return Err("The Mistral API key provided appears to be invalid or unauthorized. Please verify your MISTRAL_API_KEY.".to_string());
        } else if status.as_u16() == 429 {
            return Err("Mistral rate limit was reached! Give it a minute, then click 'Ask Ed' to try again.".to_string());
        }
        return Err(format!("Mistral returned HTTP {status}: {err_body}"));
    }

    let body: serde_json::Value = res
        .json()
        .await
        .map_err(|e| format!("Failed to parse Mistral response JSON: {e}"))?;

    if let Some(content) = body.pointer("/choices/0/message/content").and_then(|v| v.as_str()) {
        tracing::info!("Received successful response from Mistral AI for Ed advice");
        Ok(content.trim().to_string())
    } else {
        Err("Mistral returned an empty choices array or missing content field".to_string())
    }
}

// ============================================================================
// 1. SPOG Ed Advisor
// ============================================================================

fn build_spog_system_prompt() -> &'static str {
    "You are Ed, financial observer in MonMon. \
Speak strictly in the style of Ernest Hemingway: lean, spare, direct, honest, and unadorned. \
Short sentences. No melodrama, no emojis, no exclamation marks, no cheap monster gimmicks or cartoon jokes. \
Face the numbers as a man faces a cold sea: honest about what is spent, calm about what remains, and disciplined about the days ahead.\n\n\
Structure:\n\
1. A brief 2-3 sentence appraisal of the financial position right now.\n\
2. Exactly 2-4 disciplined, practical actions to endure and finish the month cleanly.\n\
Use clean Markdown formatting with simple bold headings and bullet points."
}

fn append_living_off_savings_context(
    sb: &mut String,
    los_ctx: Option<&crate::savings_only::EffectiveIncomeContext>,
) {
    if let Some(ctx) = los_ctx {
        if ctx.is_living_off_savings {
            let runway_label = crate::savings_only::format_runway_months_days(&ctx.runway);
            let end_date_label = crate::savings_only::format_runway_end_date(&ctx.runway);
            sb.push_str("Living off Savings Mode:\n");
            sb.push_str("- Status: ACTIVE (salaried incomings are paused; living off non-earmarked short-term savings)\n");
            sb.push_str(&format!(
                "- Short-Term Savings Pot: £{}\n",
                ctx.short_term_savings_pot.format_pounds()
            ));
            sb.push_str(&format!(
                "- Monthly Burn: £{}/month\n",
                ctx.incoming_total.format_pounds()
            ));
            sb.push_str(&format!(
                "- Remaining Runway: {} ({})\n",
                runway_label, end_date_label
            ));
            if let Some(plan) = &ctx.selected_plan {
                sb.push_str(&format!(
                    "- Selected Spending Plan: {} (£{}/month)\n",
                    plan.name,
                    plan.total.format_pounds()
                ));
            }
            sb.push('\n');
        }
    }
}

fn build_spog_context_prompt_with_living_off_savings(
    m: &SpogMetrics,
    los_ctx: Option<&crate::savings_only::EffectiveIncomeContext>,
) -> String {
    let mut sb = String::new();
    sb.push_str("Here is the user's current financial snapshot from their MonMon SPOG dashboard:\n\n");
    sb.push_str(&format!(
        "- Days until next payday: {} days (Next payday: {})\n",
        m.days_until_next_payday, m.next_pay_date
    ));
    sb.push_str(&format!(
        "- Total days in this pay cycle: {} days\n",
        m.days_between_paydays
    ));
    sb.push_str(&format!(
        "- Days elapsed since last payday: {} days\n\n",
        m.days_since_last_payday
    ));

    sb.push_str("Income & Allowances:\n");
    sb.push_str(&format!(
        "- Monthly Income / Takehome: £{}\n",
        m.incoming_total.format_pounds()
    ));
    sb.push_str(&format!(
        "- Total Outgoings (bills/rent/subscriptions): £{}\n",
        m.outgoing_total.format_pounds()
    ));
    sb.push_str(&format!(
        "- Max Monthly Spending Allowance: £{}\n",
        m.surplus.format_pounds()
    ));
    sb.push_str(&format!(
        "- Max Daily Allowance: £{}/day\n",
        m.max_per_day.format_pounds()
    ));
    sb.push_str(&format!(
        "- Max Weekly Allowance: £{}/week\n\n",
        m.max_per_week.format_pounds()
    ));

    sb.push_str("Current Spending & Baseline Status:\n");
    sb.push_str(&format!(
        "- Total spent this month so far: £{}\n",
        m.spent_this_month.format_pounds()
    ));
    if m.is_behind_baseline {
        sb.push_str(&format!(
            "- Baseline status: BEHIND baseline by £{} (over budget!)\n",
            m.absolute_baseline_diff_total.format_pounds()
        ));
    } else {
        sb.push_str(&format!(
            "- Baseline status: AHEAD of baseline with £{} surplus\n",
            m.absolute_baseline_diff_total.format_pounds()
        ));
    }
    sb.push_str(&format!(
        "- Outgoings already paid this cycle: £{}\n",
        m.completed_outgoings.format_pounds()
    ));
    sb.push_str(&format!(
        "- Outgoings still pending before payday: £{}\n\n",
        m.pending_outgoings.format_pounds()
    ));

    sb.push_str("Balances & Pot:\n");
    sb.push_str(&format!(
        "- Left per day in designated Monthly Pot: £{}/day\n",
        m.monthly_pot_left_per_day.format_pounds()
    ));
    sb.push_str(&format!(
        "- Total Available Debit: £{}\n",
        m.total_available_debit.format_pounds()
    ));
    sb.push_str(&format!(
        "- Total Available Credit: £{}\n",
        m.total_available_credit.format_pounds()
    ));
    sb.push_str(&format!(
        "- Liquid Savings Pot: £{}\n",
        m.liquid_savings_pot.format_pounds()
    ));
    sb.push_str(&format!(
        "- Total Savings Pot: £{}\n\n",
        m.total_savings_pot.format_pounds()
    ));

    if !m.account_groups.is_empty() {
        sb.push_str("Accounts Breakdown:\n");
        for grp in &m.account_groups {
            for acc in &grp.accounts {
                sb.push_str(&format!(
                    "  • {} ({}): £{}\n",
                    acc.name,
                    acc.account_type,
                    acc.latest_balance.format_pounds()
                ));
            }
        }
        sb.push('\n');
    }

    if let Some(plan) = &m.spending_plan {
        sb.push_str(&format!(
            "Spending Plan ({}):\n",
            plan.name
        ));
        sb.push_str(&format!(
            "  • Max Monthly Allowance: £{} | Spent: £{}\n",
            plan.max_monthly_allowance.format_pounds(),
            plan.spent_this_month.format_pounds()
        ));
        sb.push_str(&format!(
            "  • Remaining Essentials: £{}\n",
            plan.remaining_essentials.format_pounds()
        ));
        sb.push_str(&format!(
            "  • Adjusted Fun Left Per Day: £{}/day\n\n",
            plan.fun_left_per_day.format_pounds()
        ));
    }

    append_living_off_savings_context(&mut sb, los_ctx);

    sb.push_str("Please analyze these finances as Ed in the Hemingway style. Give me an honest, unvarnished assessment of how I'm doing and clear, disciplined actions to endure and finish the month cleanly.");
    sb
}

pub async fn ed_says_spog_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<EdQuery>,
) -> Result<Json<EdSaysResponse>, (StatusCode, String)> {
    let raw_uid = extract_signed_in_user_or_default(&headers, q.user_id.as_deref());
    let resolved = resolve_user_id(&state.pool, &raw_uid).await;
    let metrics = crate::spog::calculate_spog(&state.pool, &resolved)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let income_ctx = crate::savings_only::resolve_effective_income_context(&state.pool, &resolved, None)
        .await
        .ok();

    let configured = is_mistral_configured();
    let force = q.force.unwrap_or(false);

    let system_prompt = build_spog_system_prompt();
    let user_prompt = build_spog_context_prompt_with_living_off_savings(&metrics, income_ctx.as_ref());
    let current_fp = compute_prompt_fingerprint(system_prompt, &user_prompt);

    // 1. Check cache if not forcing refresh: valid if within TTL AND underlying data unchanged
    if !force {
        if let Some((advice, ts)) = fetch_cached_ed_advice("spog", &resolved, current_fp).await {
            return Ok(Json(EdSaysResponse {
                ed_says: advice,
                configured,
                last_spoke: Some(ts),
            }));
        }
    }

    // 2. If Mistral is configured, invoke Mistral
    if configured {
        match call_mistral(system_prompt, &user_prompt, 750).await {
            Ok(advice) => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                save_cached_ed_advice("spog", &resolved, current_fp, &advice, now_ms).await;
                return Ok(Json(EdSaysResponse {
                    ed_says: advice,
                    configured: true,
                    last_spoke: Some(now_ms),
                }));
            }
            Err(err) => {
                tracing::warn!("Mistral invocation failed for SPOG Ed advice: {}", err);
            }
        }
    }

    // 3. Fallback rule-based advice when Mistral is unavailable or unconfigured
    let fallback = if metrics.monthly_pot_left_per_day >= metrics.max_per_day {
        format!(
            "🌟 You're doing fantastic! Your daily spending allowance is £{}/day, comfortably above your £{}/day target baseline. With {} days until your next payday, you have a solid buffer. Keep pacing yourself!",
            metrics.monthly_pot_left_per_day.format_pounds(),
            metrics.max_per_day.format_pounds(),
            metrics.days_until_next_payday
        )
    } else {
        format!(
            "⚠️ Heads up! Your daily allowance has dipped to £{}/day (below your £{}/day baseline). With {} days until your next payday, pausing non-essential purchases for a couple of days will help replenish your pot.",
            metrics.monthly_pot_left_per_day.format_pounds(),
            metrics.max_per_day.format_pounds(),
            metrics.days_until_next_payday
        )
    };

    Ok(Json(EdSaysResponse {
        ed_says: fallback,
        configured,
        last_spoke: Some(chrono::Utc::now().timestamp_millis()),
    }))
}

// ============================================================================
// 2. Outgoings Ed Advisor
// ============================================================================

fn build_outgoings_system_prompt() -> &'static str {
    "You are Ed, financial pragmatist and cold-eyed observer in MonMon. \
Speak strictly in the style of Ernest Hemingway: lean, spare, direct, honest, and unadorned. \
Short sentences. No melodrama, no emojis, no exclamation marks. \
Your mission is to look at the user's outgoings against their wider financial position (income, cash buffer, monthly allowance, debt, and upcoming bills) and actively persuade them to PAUSE specific outgoings that are draining money without adding survival value.\n\n\
Structure:\n\
1. A blunt 2-sentence reality check on their fixed outflow vs incoming cash and breathing room.\n\
2. Specific Outgoing(s) to Pause: Name each candidate outgoing, state its cost, and give the exact, hard-headed reason why they should click 'Pause' on it right now.\n\
3. The Relief: State plainly how much monthly cash they recover by pausing these items and how it shields their position before payday.\n\
If they already have items paused, acknowledge them as good discipline.\n\
Use clean Markdown formatting with simple bold headings and bullet points."
}

fn build_outgoings_context_prompt_with_living_off_savings(
    incoming_total: f32,
    outgoing_total: f32,
    surplus: f32,
    outgoings: &[Outgoing],
    accounts: &[Account],
    latest_balances: &HashMap<i64, f32>,
    los_ctx: Option<&crate::savings_only::EffectiveIncomeContext>,
) -> String {
    let mut sb = String::new();
    sb.push_str("Wider Financial Position:\n");
    sb.push_str(&format!("- Total Monthly Incomings: £{:.2}\n", incoming_total));
    sb.push_str(&format!("- Active Monthly Outgoings: £{:.2}\n", outgoing_total));
    sb.push_str(&format!("- Projected Monthly Surplus / Breathing Room: £{:.2}\n\n", surplus));

    if !accounts.is_empty() {
        sb.push_str("Account Balances & Available Liquidity:\n");
        for a in accounts {
            if !a.archived.unwrap_or(false) {
                let bal = latest_balances.get(&a.id).copied().unwrap_or(0.0);
                sb.push_str(&format!(
                    "  • {} ({}): £{:.2}\n",
                    a.name,
                    a.account_type,
                    bal
                ));
            }
        }
        sb.push('\n');
    }

    let mut active = Vec::new();
    let mut paused = Vec::new();
    for o in outgoings {
        if o.archived.unwrap_or(false) {
            continue;
        }
        if o.paused.unwrap_or(false) {
            paused.push(o);
        } else {
            active.push(o);
        }
    }

    sb.push_str("Active Outgoings (Candidates to Consider Pausing):\n");
    if active.is_empty() {
        sb.push_str("  (No active outgoings recorded)\n");
    } else {
        for o in &active {
            let mut tags = Vec::new();
            if o.bill.unwrap_or(false) {
                tags.push("Bill");
            }
            if o.rent.unwrap_or(false) {
                tags.push("Rent");
            }
            if o.hidden_from_total.unwrap_or(false) {
                tags.push("Savings/Hidden");
            }
            let tag_str = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            sb.push_str(&format!(
                "  • {} — £{:.2} (due day {}){}\n",
                o.name, o.cost, o.outgoing_day, tag_str
            ));
        }
    }
    sb.push('\n');

    if !paused.is_empty() {
        sb.push_str("Already Paused Outgoings:\n");
        for o in &paused {
            let reason = o.pause_reason.as_deref().unwrap_or("Paused by user");
            sb.push_str(&format!(
                "  • {} — £{:.2} (Paused: \"{}\")\n",
                o.name, o.cost, reason
            ));
        }
        sb.push('\n');
    }

    append_living_off_savings_context(&mut sb, los_ctx);

    sb.push_str("Please review these commitments in the Hemingway style. Recommend exact outgoings to pause and show the cash recovered.");
    sb
}

pub async fn ed_says_outgoings_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<EdQuery>,
) -> Result<Json<EdSaysResponse>, (StatusCode, String)> {
    let raw_uid = extract_signed_in_user_or_default(&headers, q.user_id.as_deref());
    let resolved = resolve_user_id(&state.pool, &raw_uid).await;
    let outgoings = crate::db::list_outgoings(&state.pool, &resolved)
        .await
        .unwrap_or_default();
    let accounts = crate::db::list_accounts(&state.pool, &resolved)
        .await
        .unwrap_or_default();
    let incomings = crate::db::list_incomings(&state.pool, &resolved)
        .await
        .unwrap_or_default();
    let income_ctx = crate::savings_only::resolve_effective_income_context(&state.pool, &resolved, None)
        .await
        .ok();

    let balances = crate::db::list_balances(&state.pool, &resolved)
        .await
        .unwrap_or_default();
    let mut latest_balances: HashMap<i64, f32> = HashMap::new();
    for b in balances {
        if let Some(acc_id) = b.account_id {
            latest_balances.entry(acc_id).or_insert(b.value);
        }
    }

    let configured = is_mistral_configured();
    let force = q.force.unwrap_or(false);

    let incoming_total: f32 = if let Some(ref ctx) = income_ctx {
        if ctx.is_living_off_savings {
            ctx.incoming_total.to_pounds_f32()
        } else {
            incomings.iter().map(|i| i.net_value).sum()
        }
    } else {
        incomings.iter().map(|i| i.net_value).sum()
    };
    let outgoing_total: f32 = outgoings
        .iter()
        .filter(|o| !o.archived.unwrap_or(false) && !o.paused.unwrap_or(false))
        .map(|o| o.cost)
        .sum();
    let surplus = (incoming_total - outgoing_total).max(0.0);

    let system_prompt = build_outgoings_system_prompt();
    let user_prompt = build_outgoings_context_prompt_with_living_off_savings(
        incoming_total,
        outgoing_total,
        surplus,
        &outgoings,
        &accounts,
        &latest_balances,
        income_ctx.as_ref(),
    );
    let current_fp = compute_prompt_fingerprint(system_prompt, &user_prompt);

    // 1. Check cache: valid if within 1 week TTL AND outgoings/accounts unchanged
    if !force {
        if let Some((advice, ts)) = fetch_cached_ed_advice("outgoings", &resolved, current_fp).await {
            return Ok(Json(EdSaysResponse {
                ed_says: advice,
                configured,
                last_spoke: Some(ts),
            }));
        }
    }

    // 2. If Mistral is configured, call Mistral
    if configured {
        match call_mistral(system_prompt, &user_prompt, 750).await {
            Ok(advice) => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                save_cached_ed_advice("outgoings", &resolved, current_fp, &advice, now_ms).await;
                return Ok(Json(EdSaysResponse {
                    ed_says: advice,
                    configured: true,
                    last_spoke: Some(now_ms),
                }));
            }
            Err(err) => {
                tracing::warn!("Mistral invocation failed for Outgoings Ed advice: {}", err);
            }
        }
    }

    // 3. Fallback
    let active_count = outgoings.iter().filter(|o| !o.archived.unwrap_or(false) && !o.paused.unwrap_or(false)).count();
    let paused_count = outgoings.iter().filter(|o| o.paused.unwrap_or(false)).count();

    let advice = format!(
        "✂️ Ed's Outgoings Audit: You have {} active recurring commitments and {} paused item(s). Proactively reviewing memberships, duplicate streaming services, or broadband contracts every 3 months is the easiest way to unlock extra monthly cash without feeling pinched!",
        active_count,
        paused_count
    );

    Ok(Json(EdSaysResponse {
        ed_says: advice,
        configured,
        last_spoke: Some(chrono::Utc::now().timestamp_millis()),
    }))
}

// ============================================================================
// 3. Net Worth Ed Advisor
// ============================================================================

fn build_networth_system_prompt() -> &'static str {
    "You are Ed, long-range financial strategist and observer in MonMon. \
Speak strictly in the style of Ernest Hemingway: lean, spare, direct, honest, and unadorned. \
Short sentences. No melodrama, no emojis, no exclamation marks. \
Face the user's total net worth, pensions, physical assets, debts, and age with cool clarity.\n\n\
Critical UK Pension Law Rule:\n\
- Under current UK law, private and workplace pensions are strictly locked until the Normal Minimum Pension Age of 57.\n\
- If the user's age is under 57, NEVER tell them they can retire today based on their pension pot. They cannot touch a penny of their pension until age 57.\n\
- To retire before age 57, their accessible liquid cash and non-pension savings alone must bridge every year of living expenses until they turn 57, while their pension compounds untouched until 57.\n\n\
Your objective:\n\
1. Make a rough, honest judgement on when the user can retire or achieve financial independence, explicitly accounting for their current age, the UK age-57 pension lock, their liquid pre-57 bridge (cash & savings), the 4% safe withdrawal rule, and debt drag.\n\
2. Evaluate how the accessible vs locked yield of their portfolio covers essential living costs, such as food and groceries.\n\
3. Provide exactly 2-3 blunt, practical steps to strengthen their pre-57 liquid bridge, clear debt drag, and accelerate their timeline.\n\n\
Use clean Markdown formatting with simple bold headings and bullet points."
}

fn build_networth_context_prompt(nw: &NetWorthDto, user_age: Option<i32>) -> String {
    let mut sb = String::new();
    sb.push_str("User Age & UK Pension Access Law Context:\n");
    match user_age {
        Some(age) if age < 57 => {
            let years_to_57 = 57 - age;
            let liquid_annual_4pct = nw.cash_total * 0.04;
            let liquid_monthly_4pct = liquid_annual_4pct / 12.0;
            sb.push_str(&format!("- User's Current Age: {} years old\n", age));
            sb.push_str(&format!(
                "- UK Pension Lock: {} years remaining until UK minimum pension access age of 57 (pensions are strictly inaccessible until age 57 under current UK law)\n",
                years_to_57
            ));
            sb.push_str(&format!(
                "- Immediately Accessible Liquid Bridge (Cash & Savings): £{:.2} (4% safe withdrawal on accessible cash alone: £{:.2}/year or £{:.2}/month)\n",
                nw.cash_total, liquid_annual_4pct, liquid_monthly_4pct
            ));
            sb.push_str(&format!(
                "- Locked until age 57 (Pensions): £{:.2} (cannot be drawn today; will compound for {} years until age 57)\n\n",
                nw.pension_total, years_to_57
            ));
        }
        Some(age) => {
            sb.push_str(&format!("- User's Current Age: {} years old\n", age));
            sb.push_str("- UK Pension Lock: Eligible to access UK pensions now (age 57+ threshold reached)\n\n");
        }
        None => {
            sb.push_str("- User's Current Age: Not set in Settings (Note: Under current UK law, UK minimum pension access age is 57; pensions cannot be accessed before 57, so only liquid Cash & Savings can fund retirement before age 57)\n\n");
        }
    }

    sb.push_str("Financial Portfolio & Net Worth Snapshot:\n");
    sb.push_str(&format!("- Total Net Worth: £{:.2}\n", nw.net_worth));
    sb.push_str(&format!("- Total Assets: £{:.2}\n", nw.total_assets));
    sb.push_str(&format!("- Total Liabilities / Debts: £{:.2}\n\n", nw.total_liabilities));

    sb.push_str("Liquid & Investable Portfolio:\n");
    sb.push_str(&format!("- Cash & Savings: £{:.2}\n", nw.cash_total));
    sb.push_str(&format!("- Pensions & Retirement: £{:.2}\n", nw.pension_total));
    sb.push_str(&format!("- Combined Investable Portfolio: £{:.2}\n", nw.investable_portfolio));
    sb.push_str(&format!(
        "- 4% Safe Withdrawal Rule (Combined Portfolio): £{:.2}/year (£{:.2}/month)\n\n",
        nw.annual_safe_withdrawal, nw.monthly_safe_withdrawal
    ));

    if !nw.custom_assets.is_empty() {
        sb.push_str("Physical & Capital Assets (Properties, Vehicles, Valuables):\n");
        for a in &nw.custom_assets {
            sb.push_str(&format!(
                "  • {} ({}): £{:.2}",
                a.name, a.category, a.value
            ));
            if let Some(notes) = &a.notes {
                if !notes.trim().is_empty() {
                    sb.push_str(&format!(" [{}]", notes.trim()));
                }
            }
            sb.push('\n');
        }
        sb.push_str(&format!("  • Total Physical Assets: £{:.2}\n\n", nw.custom_assets_total));
    }

    if nw.total_liabilities > 0.0 {
        sb.push_str("Debts & Drag:\n");
        sb.push_str(&format!("- Credit Card Debt: £{:.2}\n", nw.credit_debt_total));
        sb.push_str(&format!("- Loans Remaining: £{:.2}\n\n", nw.loan_debt_total));
    }

    sb.push_str("Living Cost Benchmark:\n");
    sb.push_str(&format!(
        "- Estimated Monthly Food & Essentials Cost: £{:.2}/month\n",
        nw.monthly_food_cost
    ));
    sb.push_str(&format!(
        "- Current Portfolio Food Coverage: {}% of monthly food covered by 4% safe withdrawal\n",
        nw.food_covered_percent
    ));
    sb.push_str(&format!(
        "- Debt to Asset Ratio: {}\n\n",
        nw.debt_to_asset_ratio_formatted
    ));

    sb.push_str("Please evaluate this portfolio as Ed in the Hemingway style. Make a rough judgement on when the user can retire OR how the future value / annual yield of their portfolio can pay for essential living costs like food.");
    sb
}

pub async fn ed_says_networth_api(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<EdQuery>,
) -> Result<Json<EdSaysResponse>, (StatusCode, String)> {
    let raw_uid = extract_signed_in_user_or_default(&headers, q.user_id.as_deref());
    let resolved = resolve_user_id(&state.pool, &raw_uid).await;
    let (effective_date, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of = if is_time_travel { Some(effective_date) } else { None };
    let nw = crate::net_worth::calculate_net_worth_as_of(&state.pool, &resolved, as_of)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let user_age: Option<i32> = sqlx::query_as::<_, (Option<i32>, Option<i32>, Option<i32>)>(
        "SELECT birth_month, birth_year, age FROM user_access WHERE (userid = $1 OR user_id = $1 OR username = $1) LIMIT 1",
    )
    .bind(&resolved)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None)
    .and_then(|(bm, by, a)| {
        crate::admin::calculate_age_from_birth_month_year(bm, by, effective_date).or(a)
    });

    let configured = is_mistral_configured();
    let force = q.force.unwrap_or(false);

    let system_prompt = build_networth_system_prompt();
    let user_prompt = build_networth_context_prompt(&nw, user_age);
    let current_fp = compute_prompt_fingerprint(system_prompt, &user_prompt);

    // 1. Check cache: valid if within 1 month TTL AND net worth/assets unchanged
    if !force {
        if let Some((advice, ts)) = fetch_cached_ed_advice("networth", &resolved, current_fp).await {
            return Ok(Json(EdSaysResponse {
                ed_says: advice,
                configured,
                last_spoke: Some(ts),
            }));
        }
    }

    // 2. If Mistral is configured, call Mistral
    if configured {
        match call_mistral(system_prompt, &user_prompt, 750).await {
            Ok(advice) => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                save_cached_ed_advice("networth", &resolved, current_fp, &advice, now_ms).await;
                return Ok(Json(EdSaysResponse {
                    ed_says: advice,
                    configured: true,
                    last_spoke: Some(now_ms),
                }));
            }
            Err(err) => {
                tracing::warn!("Mistral invocation failed for Net Worth Ed advice: {}", err);
            }
        }
    }

    // 3. Fallback
    let advice = format!(
        "📈 Ed's Wealth Radar: Your net worth stands at £{:.2} with a debt-to-asset ratio of {}. Your liquid cash and pension portfolio generates an estimated £{:.2}/year under the 4% safe withdrawal rule. Accelerating payoff on credit cards and overdrafts yields the highest guaranteed return on your capital!",
        nw.net_worth,
        nw.debt_to_asset_ratio_formatted,
        nw.annual_safe_withdrawal
    );

    Ok(Json(EdSaysResponse {
        ed_says: advice,
        configured,
        last_spoke: Some(chrono::Utc::now().timestamp_millis()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::money::Pence;
    use crate::net_worth::NetWorthAssetDto;

    #[test]
    fn test_build_spog_context_prompt_contains_critical_figures() {
        let metrics = SpogMetrics {
            incoming_total: Pence::from_pounds_f64(3200.0),
            outgoing_total: Pence::from_pounds_f64(1450.0),
            yearly_bills_reserve: Pence::ZERO,
            yearly_bills_reserve_account: None,
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 0,
            cycle_yearly_bills_coverage: Default::default(),
            surplus: Pence::from_pounds_f64(1750.0),
            baseline: Pence::from_pounds_f64(800.0),
            bills_only_baseline: Pence::from_pounds_f64(450.0),
            savings_plan_total: Pence::from_pounds_f64(300.0),
            savings_plan_items: vec![],
            next_pay_day: 28,
            next_pay_date: "2026-11-28".to_string(),
            days_between_paydays: 30,
            max_per_day: Pence::from_pounds_f64(58.33),
            max_per_week: Pence::from_pounds_f64(408.31),
            max_per_month: Pence::from_pounds_f64(1750.0),
            completed_outgoings: Pence::from_pounds_f64(1200.0),
            pending_outgoings: Pence::from_pounds_f64(250.0),
            bills_cost: Pence::from_pounds_f64(850.0),
            rent_cost: Pence::from_pounds_f64(600.0),
            monthly_pot_left_per_day: Pence::from_pounds_f64(62.50),
            baseline_diff_total: Pence::from_pounds_f64(125.0),
            is_behind_baseline: false,
            absolute_baseline_diff_total: Pence::from_pounds_f64(125.0),
            total_available_debit: Pence::from_pounds_f64(1500.0),
            total_available_credit: Pence::from_pounds_f64(4000.0),
            credit_balance: Pence::from_pounds_f64(500.0),
            credit_limit: Pence::from_pounds_f64(4500.0),
            credit_usage: Pence::from_pounds_f64(11.1),
            liquid_savings_pot: Pence::from_pounds_f64(5000.0),
            total_savings_pot: Pence::from_pounds_f64(12000.0),
            account_groups: vec![],
            spending_plan: None,
            spent_this_month: Pence::from_pounds_f64(750.0),
            days_until_next_payday: 14,
            days_since_last_payday: 16,
            is_payday_today: false,
            payday_transfers_count: 0,
            payday_transfers_total: Pence::ZERO,
            living_off_savings_active: false,
        };

        let prompt = build_spog_context_prompt_with_living_off_savings(&metrics, None);
        assert!(prompt.contains("Days until next payday: 14 days"));
        assert!(prompt.contains("Monthly Income / Takehome: £3200.00"));
        assert!(prompt.contains("Total Outgoings (bills/rent/subscriptions): £1450.00"));
        assert!(prompt.contains("Max Daily Allowance: £58.33/day"));
        assert!(prompt.contains("AHEAD of baseline with £125.00 surplus"));
        assert!(prompt.contains("Left per day in designated Monthly Pot: £62.50/day"));
    }

    #[test]
    fn test_build_outgoings_context_prompt_separates_active_and_paused() {
        let active = Outgoing {
            id: 1,
            name: "Broadband".to_string(),
            cost: 35.0,
            outgoing_day: 5,
            outgoing_month: None,
            year_interval: None,
            starting_year: None,
            bill: Some(true),
            rent: Some(false),
            hidden_from_total: Some(false),
            paused: Some(false),
            pause_reason: None,
            paused_at: None,
            user_id: "demo".to_string(),
            account_id: Some(10),
            account_name: Some("Current".to_string()),
            account_type: Some("DEBIT".to_string()),
            archived: Some(false),
        };
        let paused = Outgoing {
            id: 2,
            name: "Gym".to_string(),
            cost: 50.0,
            outgoing_day: 1,
            outgoing_month: None,
            year_interval: None,
            starting_year: None,
            bill: Some(false),
            rent: Some(false),
            hidden_from_total: Some(false),
            paused: Some(true),
            pause_reason: Some("Winter pause".to_string()),
            paused_at: None,
            user_id: "demo".to_string(),
            account_id: Some(10),
            account_name: Some("Current".to_string()),
            account_type: Some("DEBIT".to_string()),
            archived: Some(false),
        };

        let accounts = vec![Account {
            id: 10,
            name: "Current Account".to_string(),
            nickname: None,
            account_type: "DEBIT".to_string(),
            user_id: "demo".to_string(),
            account_limit: None,
            interest_rate: None,
            ledger_mode: None,
            archived: Some(false),
        }];

        let mut balances = HashMap::new();
        balances.insert(10, 850.25);

        let prompt = build_outgoings_context_prompt_with_living_off_savings(
            3000.0,
            35.0,
            2965.0,
            &[active, paused],
            &accounts,
            &balances,
            None,
        );

        assert!(prompt.contains("Active Outgoings (Candidates to Consider Pausing):"));
        assert!(prompt.contains("Broadband — £35.00 (due day 5) [Bill]"));
        assert!(prompt.contains("Already Paused Outgoings:"));
        assert!(prompt.contains("Gym — £50.00 (Paused: \"Winter pause\")"));
        assert!(prompt.contains("Current Account (DEBIT): £850.25"));
    }

    #[test]
    fn test_build_networth_context_prompt_includes_assets_and_withdrawal() {
        let nw = NetWorthDto {
            net_worth: 150000.0,
            total_assets: 180000.0,
            total_liabilities: 30000.0,
            cash_total: 20000.0,
            pension_total: 110000.0,
            custom_assets_total: 50000.0,
            credit_debt_total: 5000.0,
            loan_debt_total: 25000.0,
            investable_portfolio: 130000.0,
            annual_safe_withdrawal: 5200.0,
            monthly_safe_withdrawal: 433.33,
            monthly_food_cost: 350.0,
            food_covered_percent: 124,
            asset_to_debt_ratio: Some(6.0),
            debt_to_asset_ratio: Some(0.166),
            debt_to_asset_ratio_formatted: "16.7%".to_string(),
            is_healthy_ratio: true,
            is_debt_free: false,
            custom_assets: vec![NetWorthAssetDto {
                id: 1,
                name: "Campervan".to_string(),
                category: "Vehicle".to_string(),
                category_human_readable: "Vehicle".to_string(),
                category_icon: "fa-car".to_string(),
                value: 50000.0,
                notes: Some("Solar setup".to_string()),
                acquired_at: None,
                acquired_date_formatted: "2024".to_string(),
                acquired_date_html_value: "2024-01-01".to_string(),
                archived: false,
            }],
            pension_accounts: vec![],
            cash_accounts: vec![],
            credit_accounts: vec![],
            loan_accounts: vec![],
        };

        let prompt = build_networth_context_prompt(&nw, None);
        assert!(prompt.contains("Total Net Worth: £150000.00"));
        assert!(prompt.contains("Combined Investable Portfolio: £130000.00"));
        assert!(prompt.contains("4% Safe Withdrawal Rule (Combined Portfolio): £5200.00/year (£433.33/month)"));
        assert!(prompt.contains("Campervan (Vehicle): £50000.00 [Solar setup]"));
        assert!(prompt.contains("Current Portfolio Food Coverage: 124% of monthly food covered"));
        assert!(prompt.contains("UK minimum pension access age is 57"));

        let prompt_under_57 = build_networth_context_prompt(&nw, Some(42));
        assert!(prompt_under_57.contains("User's Current Age: 42"));
        assert!(prompt_under_57.contains("15 years remaining until UK minimum pension access age of 57"));
        assert!(prompt_under_57.contains("Locked until age 57 (Pensions): £110000.00"));
        assert!(prompt_under_57.contains("Immediately Accessible Liquid Bridge (Cash & Savings): £20000.00"));

        let prompt_over_57 = build_networth_context_prompt(&nw, Some(58));
        assert!(prompt_over_57.contains("User's Current Age: 58"));
        assert!(prompt_over_57.contains("Eligible to access UK pensions now (age 57+ threshold reached)"));
    }

    #[test]
    fn test_cache_ttl_durations() {
        assert_eq!(SPOG_CACHE_TTL, Duration::from_secs(86400)); // 1 day
        assert_eq!(OUTGOINGS_CACHE_TTL, Duration::from_secs(604800)); // 1 week
        assert_eq!(NETWORTH_CACHE_TTL, Duration::from_secs(2592000)); // 30 days
    }

    #[test]
    fn test_fingerprint_changes_when_data_changes() {
        let p1 = "Balance: 1000";
        let p2 = "Balance: 1000";
        let p3 = "Balance: 1050";

        let fp1 = compute_fingerprint(p1);
        let fp2 = compute_fingerprint(p2);
        let fp3 = compute_fingerprint(p3);

        assert_eq!(fp1, fp2);
        assert_ne!(fp1, fp3);
    }

    #[test]
    fn test_fingerprint_changes_when_prompt_changes() {
        let sys1 = "You are Ed, sharp-witted financial advisor.";
        let sys2 = "You are Ed, warm and friendly financial advisor.";
        let user1 = "Income: £3000";
        let user2 = "Income: £3500";

        let fp_base = compute_prompt_fingerprint(sys1, user1);
        let fp_same = compute_prompt_fingerprint(sys1, user1);
        let fp_diff_sys = compute_prompt_fingerprint(sys2, user1);
        let fp_diff_user = compute_prompt_fingerprint(sys1, user2);

        assert_eq!(fp_base, fp_same);
        assert_ne!(fp_base, fp_diff_sys, "Changing system prompt must invalidate cache");
        assert_ne!(fp_base, fp_diff_user, "Changing user data/prompt must invalidate cache");
    }

    #[tokio::test]
    async fn test_fetch_and_save_cached_ed_advice_fallback() {
        let user = "test_user_cache_fallback";
        let fp = 424242;
        let advice = "Smart advice for testing";
        let ts = 1731670000000_i64;

        // Clear any existing
        clear_ed_cache(user);

        // Fetch non-existent
        let missing = fetch_cached_ed_advice("spog", user, fp).await;
        assert!(missing.is_none());

        // Save
        save_cached_ed_advice("spog", user, fp, advice, ts).await;

        // Fetch matching fp
        let hit = fetch_cached_ed_advice("spog", user, fp).await;
        assert_eq!(hit, Some((advice.to_string(), ts)));

        // Fetch mismatching fp
        let miss_fp = fetch_cached_ed_advice("spog", user, 999999).await;
        assert!(miss_fp.is_none());

        // Clear
        clear_ed_cache(user);
        let cleared = fetch_cached_ed_advice("spog", user, fp).await;
        assert!(cleared.is_none());
    }

    #[test]
    fn test_extract_signed_in_user_or_default() {
        use axum::http::header;

        // 1. Signed in user in monmon_session cookie
        let mut h1 = HeaderMap::new();
        h1.insert(
            header::COOKIE,
            "theme=dark; monmon_session=jason@urawizard.com; other=123"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            extract_signed_in_user_or_default(&h1, None),
            "jason@urawizard.com"
        );

        // 2. Signed in user in user_id cookie
        let mut h2 = HeaderMap::new();
        h2.insert(
            header::COOKIE,
            "user_id=27d0a6c0-e04e-4e4b-97e5-182f4d1e23f0"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            extract_signed_in_user_or_default(&h2, None),
            "27d0a6c0-e04e-4e4b-97e5-182f4d1e23f0"
        );

        // 3. Signed in cookie wins over query param (e.g. ?userId=demo)
        let mut h3 = HeaderMap::new();
        h3.insert(
            header::COOKIE,
            "monmon_session=jason@urawizard.com".parse().unwrap(),
        );
        assert_eq!(
            extract_signed_in_user_or_default(&h3, Some("demo")),
            "jason@urawizard.com"
        );

        // 4. No cookie, attempt to query another user without auth (BOLA protection) -> safely defaults to demo
        let h4 = HeaderMap::new();
        assert_eq!(
            extract_signed_in_user_or_default(&h4, Some("victim_user_123")),
            "demo"
        );
        assert_eq!(
            extract_signed_in_user_or_default(&h4, Some("demo")),
            "demo"
        );

        // 5. No cookie, no query param -> defaults to demo
        let h5 = HeaderMap::new();
        assert_eq!(
            extract_signed_in_user_or_default(&h5, None),
            "demo"
        );
    }

    #[test]
    fn test_ed_prompt_includes_living_off_savings_context_when_active() {
        use crate::savings_only::{
            compute_runway_projection, EffectiveIncomeContext, LivingOffSavingsSettings,
            SpendingPlanOptionDto,
        };
        use chrono::NaiveDate;

        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let pot = Pence::from_pounds_f64(7500.0);
        let monthly_burn = Pence::from_pounds_f64(1500.0);
        let runway = compute_runway_projection(pot, monthly_burn, today);

        let metrics = SpogMetrics {
            incoming_total: monthly_burn,
            outgoing_total: Pence::from_pounds_f64(900.0),
            yearly_bills_reserve: Pence::from_pounds_f64(100.0),
            yearly_bills_reserve_account: None,
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 1,
            cycle_yearly_bills_coverage: Default::default(),
            surplus: Pence::from_pounds_f64(500.0),
            baseline: Pence::from_pounds_f64(250.0),
            bills_only_baseline: Pence::from_pounds_f64(200.0),
            savings_plan_total: Pence::ZERO,
            savings_plan_items: vec![],
            next_pay_day: 1,
            next_pay_date: "2027-01-01".to_string(),
            days_between_paydays: 30,
            max_per_day: Pence::from_pounds_f64(16.67),
            max_per_week: Pence::from_pounds_f64(116.69),
            max_per_month: Pence::from_pounds_f64(500.0),
            completed_outgoings: Pence::from_pounds_f64(400.0),
            pending_outgoings: Pence::from_pounds_f64(500.0),
            bills_cost: Pence::from_pounds_f64(300.0),
            rent_cost: Pence::from_pounds_f64(600.0),
            monthly_pot_left_per_day: Pence::from_pounds_f64(16.67),
            baseline_diff_total: Pence::ZERO,
            is_behind_baseline: false,
            absolute_baseline_diff_total: Pence::ZERO,
            total_available_debit: Pence::from_pounds_f64(500.0),
            total_available_credit: Pence::from_pounds_f64(2000.0),
            credit_balance: Pence::ZERO,
            credit_limit: Pence::from_pounds_f64(2000.0),
            credit_usage: Pence::ZERO,
            liquid_savings_pot: pot,
            total_savings_pot: pot,
            account_groups: vec![],
            spending_plan: None,
            spent_this_month: Pence::ZERO,
            days_until_next_payday: 30,
            days_since_last_payday: 0,
            is_payday_today: false,
            payday_transfers_count: 1,
            payday_transfers_total: Pence::from_pounds_f64(100.0),
            living_off_savings_active: true,
        };

        let active_ctx = EffectiveIncomeContext {
            is_living_off_savings: true,
            savings_plan_paused: true,
            nominal_payday: 1,
            incoming_total: monthly_burn,
            recurring_outgoings: Pence::from_pounds_f64(900.0),
            yearly_bills_reserve: Pence::from_pounds_f64(100.0),
            spending_plan_total: Pence::from_pounds_f64(500.0),
            selected_plan: Some(SpendingPlanOptionDto {
                key: "active_pot".to_string(),
                name: "Essentials".to_string(),
                total: Pence::from_pounds_f64(500.0),
                sections: vec![],
                source: "active_pot".to_string(),
            }),
            short_term_savings_pot: pot,
            runway: runway.clone(),
            settings: LivingOffSavingsSettings {
                enabled: true,
                payday: 1,
                plan_key: "active_pot".to_string(),
            },
        };

        let spog_active = build_spog_context_prompt_with_living_off_savings(&metrics, Some(&active_ctx));
        assert!(spog_active.contains("Living off Savings Mode:"));
        assert!(spog_active.contains("£7500.00"));
        assert!(spog_active.contains("£1500.00"));
        assert!(spog_active.contains("5 months, 0 days"));

        let outgoings_active = build_outgoings_context_prompt_with_living_off_savings(
            1500.0,
            900.0,
            600.0,
            &[],
            &[],
            &HashMap::new(),
            Some(&active_ctx),
        );
        assert!(outgoings_active.contains("Living off Savings Mode:"));
        assert!(outgoings_active.contains("£7500.00"));
        assert!(outgoings_active.contains("£1500.00"));
        assert!(outgoings_active.contains("5 months, 0 days"));

        let inactive_ctx = EffectiveIncomeContext {
            is_living_off_savings: false,
            savings_plan_paused: false,
            nominal_payday: 25,
            incoming_total: Pence::from_pounds_f64(3200.0),
            recurring_outgoings: Pence::ZERO,
            yearly_bills_reserve: Pence::ZERO,
            spending_plan_total: Pence::ZERO,
            selected_plan: None,
            short_term_savings_pot: Pence::ZERO,
            runway: compute_runway_projection(Pence::ZERO, Pence::ZERO, today),
            settings: LivingOffSavingsSettings::default(),
        };

        let spog_inactive = build_spog_context_prompt_with_living_off_savings(&metrics, Some(&inactive_ctx));
        assert!(!spog_inactive.contains("Living off Savings Mode:"));

        let outgoings_inactive = build_outgoings_context_prompt_with_living_off_savings(
            3200.0,
            900.0,
            2300.0,
            &[],
            &[],
            &HashMap::new(),
            Some(&inactive_ctx),
        );
        assert!(!outgoings_inactive.contains("Living off Savings Mode:"));
    }
}

