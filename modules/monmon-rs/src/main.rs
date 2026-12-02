mod admin;
pub mod anchoring;
pub mod auth;
pub mod authz;
mod bank_sync;
mod db;
mod dig;
mod ed;
mod historic_spent;
mod landing;
mod management;
pub mod money;
mod models;
mod net_worth;
mod nommon;
mod passkey;
mod plans;
mod pot;
mod savings_only;
mod savings_plan;
mod search;
mod spog;
mod statement;
pub mod time_travel;
mod transfers;
mod waste_bin;

pub const BUILD_HASH: &str = env!("BUILD_HASH");
pub const BUILD_COMMIT: &str = env!("BUILD_COMMIT");
pub const BUILD_NUMBER: &str = env!("BUILD_NUMBER");
pub const BUILD_TIMESTAMP: &str = env!("BUILD_TIMESTAMP");

use askama::Template;
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
    routing::{delete, get, post, put},
    Router,
};
use models::{
    Account, Balance, ErraticBalance, Incoming, NewAccount, NewBalance, NewIncoming, NewOutgoing,
    Outgoing, UpdateAccount, UpdateIncoming, UpdateOutgoing,
};
use serde::Deserialize;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::env;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::info;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuery {
    pub user_id: String,
    pub threshold: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PausePayload {
    pub reason: String,
    pub user_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnpausePayload {
    pub user_id: String,
}

fn base64_url_decode(input: &str) -> Option<Vec<u8>> {
    let mut s = input.replace('-', "+").replace('_', "/");
    match s.len() % 4 {
        2 => s.push_str("=="),
        3 => s.push('='),
        _ => {}
    }
    const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (i, &b) in B64_TABLE.iter().enumerate() {
        lookup[b as usize] = i as u8;
    }
    let bytes = s.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks(4) {
        let b0 = lookup[chunk[0] as usize];
        let b1 = lookup[chunk[1] as usize];
        let b2 = if chunk[2] == b'=' { 0 } else { lookup[chunk[2] as usize] };
        let b3 = if chunk[3] == b'=' { 0 } else { lookup[chunk[3] as usize] };
        if b0 == 255 || b1 == 255 || (chunk[2] != b'=' && b2 == 255) || (chunk[3] != b'=' && b3 == 255) {
            return None;
        }
        let triple = ((b0 as u32) << 18) | ((b1 as u32) << 12) | ((b2 as u32) << 6) | (b3 as u32);
        out.push(((triple >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((triple & 0xFF) as u8);
        }
    }
    Some(out)
}

#[derive(Debug, Default)]
struct IdTokenClaims {
    sub: Option<String>,
    preferred_username: Option<String>,
    email: Option<String>,
}

fn extract_claims_from_id_token(id_token: &str) -> Option<IdTokenClaims> {
    let parts: Vec<&str> = id_token.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let decoded = base64_url_decode(parts[1])?;
    let val: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    Some(IdTokenClaims {
        sub: val.get("sub").and_then(|v| v.as_str()).map(|s| s.to_string()),
        preferred_username: val.get("preferred_username").and_then(|v| v.as_str()).map(|s| s.to_string()),
        email: val.get("email").and_then(|v| v.as_str()).map(|s| s.to_string()),
    })
}

#[allow(dead_code)]
fn extract_username_from_id_token(id_token: &str) -> Option<String> {
    let claims = extract_claims_from_id_token(id_token)?;
    claims.preferred_username.or(claims.email).or(claims.sub)
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub user_id: Option<String>,
    pub username: Option<String>,
}

pub async fn callback_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<CallbackQuery>,
) -> Response {
    let host_header = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");

    let target = params.state.unwrap_or_else(|| "/spog".to_string());
    let clean_target = if target.starts_with('/') {
        target
    } else {
        "/spog".to_string()
    };

    let mut user_ident = params.user_id.or(params.username).unwrap_or_default();
    let mut resolved_username = user_ident.clone();
    let mut resolved_email: Option<String> = None;
    let mut resolved_sub: Option<String> = None;
    let mut raw_id_token: Option<String> = None;

    if user_ident.is_empty() {
        if let Some(ref code) = params.code {
            let client = reqwest::Client::new();
            let redirect_uri = if host_header.contains("dryark.uk") {
                "https://monmon.dryark.uk/callback".to_string()
            } else if let Ok(ru) = std::env::var("REDIRECT_URI") {
                ru
            } else if !host_header.is_empty() {
                format!("http://{}/callback", host_header)
            } else {
                "http://localhost:9000/callback".to_string()
            };
            let client_secret = std::env::var("OIDC_CLIENT_SECRET").unwrap_or_default();

            let rauthy_hosts = [
                std::env::var("RAUTHY_INTERNAL_URL").unwrap_or_default(),
                "http://rauthy:8085".to_string(),
                "http://127.0.0.1:8085".to_string(),
                "http://localhost:8085".to_string(),
            ];

            for host in rauthy_hosts {
                if host.is_empty() {
                    continue;
                }
                let token_url = format!("{}/auth/v1/oidc/token", host);
                let form = [
                    ("grant_type", "authorization_code"),
                    ("code", code.as_str()),
                    ("redirect_uri", redirect_uri.as_str()),
                    ("client_id", "monmon-web"),
                    ("client_secret", client_secret.as_str()),
                ];
                match client.post(&token_url).form(&form).send().await {
                    Ok(res) => {
                        let status = res.status();
                        if status.is_success() {
                            if let Ok(json) = res.json::<serde_json::Value>().await {
                                if let Some(id_token) = json.get("id_token").and_then(|v| v.as_str()) {
                                    raw_id_token = Some(id_token.to_string());

                                    if let Some(claims) = extract_claims_from_id_token(id_token) {
                                        resolved_email = claims.email.clone();
                                        resolved_sub = claims.sub.clone();
                                        if let Some(u) = claims.preferred_username {
                                            resolved_username = u.clone();
                                            user_ident = u;
                                            break;
                                        } else if let Some(e) = claims.email {
                                            resolved_username = e.clone();
                                            user_ident = e;
                                            break;
                                        } else if let Some(s) = claims.sub {
                                            resolved_username = s.clone();
                                            user_ident = s;
                                            break;
                                        }
                                    }
                                }
                            }
                        } else {
                            let err_body = res.text().await.unwrap_or_default();
                            tracing::warn!("OIDC token exchange failed at {}: status={}, body={}", token_url, status, err_body);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("OIDC token request connection error to {}: {}", token_url, e);
                    }
                }
            }
        }
    }

    if user_ident.is_empty() {
        tracing::error!("OIDC callback failed to resolve user identifier; redirecting to login");
        return axum::response::Redirect::to("/login?error=auth_failed").into_response();
    }

    // Resolve canonical user UUID in Postgres
    let canonical_uid = crate::spog::resolve_user_id(&state.pool, &user_ident).await;

    // Check user_access approval status or register as PENDING if new user
    let access_row = sqlx::query_as::<_, admin::UserAccessRow>(
        r#"
        SELECT id, userid, username, email, status, createdat, approvedat, approvedby
        FROM user_access
        WHERE userid = $1 
           OR userid = $2
           OR (username IS NOT NULL AND LOWER(username) = LOWER($1))
           OR (username IS NOT NULL AND LOWER(username) = LOWER($3))
           OR (email IS NOT NULL AND LOWER(email) = LOWER($1))
           OR ($4 IS NOT NULL AND email IS NOT NULL AND LOWER(email) = LOWER($4))
           OR ($5 IS NOT NULL AND userid = $5)
        ORDER BY CASE WHEN status = 'APPROVED' THEN 1 ELSE 2 END, id ASC
        LIMIT 1
        "#,
    )
    .bind(&user_ident)
    .bind(&canonical_uid)
    .bind(&resolved_username)
    .bind(&resolved_email)
    .bind(&resolved_sub)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);

    let status = match access_row {
        Some(row) => row.status,
        None => {
            // New user registration flow: auto-insert as PENDING
            let next_id: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) + 1 FROM user_access")
                .fetch_one(&state.pool)
                .await
                .unwrap_or(1);

            let email_candidate = resolved_email.clone().or_else(|| {
                if user_ident.contains('@') {
                    Some(user_ident.clone())
                } else {
                    None
                }
            });

            let insert_res = sqlx::query(
                r#"
                INSERT INTO user_access (id, userid, username, email, status, createdat, created_at, updated_at)
                VALUES ($1, $2, $3, $4, 'PENDING', NOW(), NOW(), NOW())
                ON CONFLICT (userid) DO NOTHING
                "#,
            )
            .bind(next_id)
            .bind(&canonical_uid)
            .bind(&resolved_username)
            .bind(&email_candidate)
            .execute(&state.pool)
            .await;

            if let Err(e) = insert_res {
                tracing::warn!("Failed to auto-insert new user into user_access: {}", e);
            }

            "PENDING".to_string()
        }
    };

    let is_prod = clean_target.contains("dryark.uk") || host_header.contains("dryark.uk");
    let secure_flag = if is_prod { "; Secure" } else { "" };

    let destination = if status == "APPROVED" {
        clean_target
    } else {
        "/waitinglist".to_string()
    };

    let cookie_val = format!("user_id={}; Path=/; HttpOnly; SameSite=Lax{}", canonical_uid, secure_flag);
    let session_val = format!("monmon_session={}; Path=/; SameSite=Lax{}", resolved_username, secure_flag);
    let auth_val = format!("authenticated=true; Path=/; SameSite=Lax{}", secure_flag);
    let play_session_val = format!("PLAY_SESSION=authenticated; Path=/{}", secure_flag);

    let mut builder = Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, destination)
        .header(header::SET_COOKIE, cookie_val)
        .header(header::SET_COOKIE, session_val)
        .header(header::SET_COOKIE, auth_val)
        .header(header::SET_COOKIE, play_session_val);

    if let Some(id_token) = raw_id_token {
        let id_token_cookie = format!(
            "id_token={}; Path=/; HttpOnly; SameSite=Lax{}",
            id_token, secure_flag
        );
        builder = builder.header(header::SET_COOKIE, id_token_cookie);
    }

    builder.body(axum::body::Body::empty()).unwrap()
}

#[tokio::main]
async fn main() {
    // Load .env variables from current directory or project root
    let _ = dotenvy::dotenv();
    let _ = dotenvy::from_filename(".env");
    let _ = dotenvy::from_filename("../../.env");
    let _ = dotenvy::from_filename("../.env");
    let _ = dotenvy::from_filename("/app/.env");

    tracing_subscriber::fmt::init();

    let db_url = env::var("DB_URL")
        .or_else(|_| env::var("DATABASE_URL"))
        .unwrap_or_else(|_| "postgres://postgres:docker@127.0.0.1:5432/monmon-play".to_string());

    // Normalize jdbc:postgresql:// if present
    let clean_db_url = db_url.replace("jdbc:postgresql://", "postgres://");

    info!("Connecting to PostgreSQL at {}", clean_db_url);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&clean_db_url)
        .await
        .expect("Failed to connect to PostgreSQL");

    let _ = passkey::init_passkey_table(&pool).await;
    db::run_schema_migrations(&pool).await;

    let state = Arc::new(AppState { pool });

    let app = Router::new()
        // Landing & Public Gateway
        .route("/", get(landing::get_landing_page))
        .route("/about", get(landing::get_landing_page))
        .route("/health", get(landing::get_health_api))
        .route("/api/version", get(landing::get_version_api))
        .route("/offline", get(landing::get_offline_page))
        .route("/sw.js", get(serve_service_worker_handler))
        .route("/api/user/accessStatus", get(landing::get_access_status_api))
        .route("/api/search", get(search::search_api))
        .route("/login", get(get_login_page).post(get_login_page))
        .route("/signup", get(get_login_page).post(get_login_page))
        .route("/logout", get(logout_handler))
        .route("/centralLogout", get(logout_handler))
        .route("/callback", get(callback_handler).post(callback_handler))
        // Ed Says AI Financial Copilot
        .route("/api/ed-says", get(ed::ed_says_spog_api))
        .route("/api/ed-says-outgoings", get(ed::ed_says_outgoings_api))
        .route("/api/ed-says-networth", get(ed::ed_says_networth_api))
        // Settings & Waiting List
        .route("/settings", get(admin::get_settings).post(admin::post_settings))
        .route("/settings/livingOffSavings", post(admin::post_living_off_savings))
        .route("/settings/approveUser/:id", post(admin::approve_user_handler))
        .route("/settings/rejectUser/:id", post(admin::reject_user_handler))
        .route("/waitinglist", get(admin::get_waiting_list))
        // Waste Bin (30-day recovery)
        .route("/wasteBin", get(waste_bin::get_waste_bin_page))
        .route("/wasteBin/recover/:entity_type/:id", post(waste_bin::recover_item_form))
        .route("/api/waste-bin", get(waste_bin::list_waste_bin_api))
        .route("/api/waste-bin/:entity_type/:id/recover", post(waste_bin::recover_item_api))
        .route("/myOutgoings", get(management::get_outgoings_page))
        .route("/myOutgoings/yearlyTargetAccount", post(management::post_yearly_bills_target_account))
        .route("/api/outgoings/yearly-target-account", post(management::post_yearly_bills_target_account))
        .route("/editOutgoing/:id", get(management::get_edit_outgoing_page))
        .route("/updateOutgoing/:id", post(management::post_update_outgoing_form))
        .route("/updateOutgoing", post(management::post_update_outgoing_form_direct))
        .route("/binOutgoing/:id", delete(management::get_bin_outgoing))
        .route("/myAccounts", get(management::get_accounts_page))
        .route("/editAccount/:id", get(management::get_edit_account_page))
        .route("/updateAccount/:id", post(management::post_update_account_form))
        .route("/updateAccount", post(management::post_update_account_form_direct))
        .route("/binAccount/:id", delete(management::get_bin_account))
        .route("/myIncomings", get(management::get_incomings_page))
        .route("/editIncoming/:id", get(management::get_edit_incoming_page))
        .route("/updateIncoming/:id", post(management::post_update_incoming_form))
        .route("/updateIncoming", post(management::post_update_incoming_form_direct))
        .route("/binIncoming/:id", delete(management::get_bin_incoming))
        .route("/myBalances", get(management::get_balances_page))
        .route("/account", post(management::post_account_form))
        .route("/incoming", post(management::post_incoming_form))
        .route("/outgoing", post(management::post_outgoing_form))
        .route("/balance", post(management::post_balance_form))
        .route("/balance/:id/delete", delete(management::post_delete_balance))
        .route("/api/balances/erratic", get(management::get_erratic_balances_api))
        .route("/pauseOutgoing/:id", post(management::pause_outgoing_web))
        .route("/unpauseOutgoing/:id", put(management::unpause_outgoing_web))
        // Accounts
        .route(
            "/internal/accounts",
            get(list_accounts_handler).post(create_account_handler),
        )
        .route(
            "/internal/accounts/:id",
            get(get_account_handler).put(update_account_handler),
        )
        .route("/internal/accounts/:id/archive", post(archive_account_handler))
        .route(
            "/internal/accounts/:id/toggleLedger",
            post(toggle_ledger_account_handler),
        )
        // Incomings
        .route(
            "/internal/incomings",
            get(list_incomings_handler).post(create_incoming_handler),
        )
        .route(
            "/internal/incomings/:id",
            get(get_incoming_handler).put(update_incoming_handler),
        )
        .route(
            "/internal/incomings/:id/archive",
            post(archive_incoming_handler),
        )
        // Outgoings
        .route(
            "/internal/outgoings",
            get(list_outgoings_handler).post(create_outgoing_handler),
        )
        .route("/internal/outgoings/rents", get(list_rents_handler))
        .route("/internal/outgoings/bills", get(list_bills_handler))
        .route(
            "/internal/outgoings/:id",
            get(get_outgoing_handler).put(update_outgoing_handler),
        )
        .route(
            "/internal/outgoings/:id/archive",
            post(archive_outgoing_handler),
        )
        .route("/internal/outgoings/:id/pause", post(pause_outgoing_handler))
        .route(
            "/internal/outgoings/:id/unpause",
            post(unpause_outgoing_handler),
        )
        // Balances
        .route(
            "/internal/balances",
            get(list_balances_handler).post(create_balance_handler),
        )
        .route("/internal/balances/erratic", get(erratic_balances_handler))
        // SPOG (Single Point of Glass) & Spending Pace
        .route("/api/spog/metrics", get(get_spog_metrics))
        .route("/api/spog/spending-pace", get(get_spending_pace))
        .route("/spog", get(get_spog_page))
        .route("/transfers", get(transfers::get_transfers_page))
        .route("/transfer-window", get(transfers::get_transfers_page))
        .route("/api/transfers", get(transfers::get_transfers_api))
        .route("/spendingPace", get(get_spending_pace_page_handler))
        .route("/historicSpent", get(historic_spent::get_historic_spent_page))
        // NomMon (Smart Grocery & Meal Planner)
        .route("/nommon", get(nommon::get_nommon_page))
        .route("/api/nommon/plan", get(nommon::get_nommon_plan_api))
        .route("/api/nommon/lock", post(nommon::lock_nommon_plan_api))
        .route("/api/nommon/unlock", post(nommon::unlock_nommon_plan_api))
        // Bank Sync & Monzo
        .route("/bank", get(bank_sync::get_bank_sync_page))
        .route(
            "/bank/transactions",
            get(bank_sync::list_bank_transactions_api),
        )
        .route(
            "/bank/monzo/connect",
            get(bank_sync::connect_monzo_oauth).post(bank_sync::connect_monzo_oauth),
        )
        .route(
            "/bank/monzo/callback",
            get(bank_sync::monzo_oauth_callback),
        )
        .route(
            "/bank/monzo/refresh",
            post(bank_sync::refresh_monzo_token),
        )
        .route(
            "/bank/monzo/verify",
            post(bank_sync::verify_monzo_connection),
        )
        .route(
            "/bank/monzo/disconnect",
            post(bank_sync::disconnect_monzo),
        )
        .route(
            "/bank/monzo/webhooks/sync",
            post(bank_sync::sync_monzo_webhooks),
        )
        .route(
            "/bank/monzo/balances/refresh",
            post(bank_sync::refresh_monzo_balances),
        )
        .route(
            "/bank/account/:id/toggle-mode",
            post(bank_sync::toggle_account_ledger_mode),
        )
        .route(
            "/bank/sync/account/:id",
            post(bank_sync::sync_single_monzo_account),
        )
        .route(
            "/bank/transactions/clear/:id",
            post(bank_sync::clear_account_transactions),
        )
        .route(
            "/bank/monzo/webhooks/status",
            get(bank_sync::get_monzo_webhook_status_api),
        )
        .route(
            "/api/monzo/webhook",
            post(bank_sync::handle_monzo_webhook_api),
        )
        // Plans & Sharing Hub
        .route("/myPlans", get(plans::get_plans_page))
        .route("/plans", get(plans::get_plans_page))
        .route("/plan", post(plans::post_add_plan))
        .route("/binPlan/:id", delete(plans::get_bin_plan))
        .route("/plans/updateSavingsPayoffPercentage", put(plans::get_update_savings_payoff_percentage))
        // Monthly Pot & Spending Plan
        .route("/myMonthlyPot", get(pot::get_monthly_pot_page))
        .route("/spendingPlan", get(pot::get_monthly_pot_page))
        .route("/spendingPlans", get(pot::get_monthly_pot_page))
        .route("/pot", post(pot::post_pot_form))
        .route("/pot/applyGruelling", post(pot::post_apply_gruelling))
        .route("/binPot/:id", delete(pot::get_bin_pot))
        .route("/binPreset/:id", delete(pot::get_bin_preset))
        .route("/pot/preset/delete/:id", delete(pot::get_bin_preset))
        .route("/pot/preset/save", post(pot::post_save_preset))
        // Savings Plan & Priority Queue
        .route(
            "/api/savings-plan",
            get(savings_plan::get_savings_plan_api),
        )
        .route(
            "/api/savings-plan/item",
            post(savings_plan::create_savings_plan_item_api),
        )
        .route(
            "/api/savings-plan/item/:id",
            delete(savings_plan::delete_item_api),
        )
        .route(
            "/api/savings-plan/item/:id/move-up",
            post(savings_plan::move_item_up_api),
        )
        .route(
            "/api/savings-plan/item/:id/move-down",
            post(savings_plan::move_item_down_api),
        )
        .route(
            "/api/savings-plan/item/:id/toggle-lock",
            post(savings_plan::toggle_lock_api),
        )
        .route("/savingsPlan", get(savings_plan::get_savings_plan_page))
        .route("/savingsPlans", get(savings_plan::get_savings_plan_page))
        .route("/mySavingsPlan", get(savings_plan::get_savings_plan_page))
        .route("/savingsPlan/addItem", post(savings_plan::add_item_form_handler))
        .route("/savingsPlan/moveUp/:id", post(savings_plan::move_up_form_handler))
        .route("/savingsPlan/moveDown/:id", post(savings_plan::move_down_form_handler))
        .route("/savingsPlan/moveToTop/:id", post(savings_plan::move_to_top_form_handler))
        .route("/savingsPlan/moveToBottom/:id", post(savings_plan::move_to_bottom_form_handler))
        .route("/savingsPlan/toggleLock/:id", post(savings_plan::toggle_lock_form_handler))
        .route("/savingsPlan/updatePercentage", post(savings_plan::update_percentage_form_handler))
        .route("/savingsPlan/balanceEvenly/:id", post(savings_plan::balance_evenly_form_handler))
        .route("/savingsPlan/trimDeficit/:id", post(savings_plan::trim_deficit_form_handler))
        .route("/savingsPlan/saveAllocations/:id", post(savings_plan::save_allocations_form_handler))
        .route("/savingsPlan/addAllOverdrafts", post(savings_plan::add_all_overdrafts_form_handler))
        .route("/savingsPlan/addAllCreditCards", post(savings_plan::add_all_credit_cards_form_handler))
        .route("/editSavingsPlanItem/:id", get(savings_plan::get_edit_savings_plan_item_page))
        .route("/savingsPlan/editItem/:id", get(savings_plan::get_edit_savings_plan_item_page))
        .route("/savingsPlan/updateItem/:id", post(savings_plan::update_item_form_handler))
        .route("/binSavingsPlanItem/:id", delete(savings_plan::bin_item_handler))
        .route("/binSavingsPlan/:id", delete(savings_plan::bin_plan_handler))
        // Savings Only (Living off Savings)
        .route("/savingsOnly", get(savings_only::get_savings_only_page))
        .route("/api/savingsOnly", get(savings_only::get_savings_only_api))
        .route(
            "/api/savingsOnly/status",
            get(savings_only::get_savings_only_status_api),
        )
        // Passkey / WebAuthn APIs
        .route("/api/auth/passkey/options", get(passkey::get_passkey_options_api))
        .route("/api/auth/passkey/register", post(passkey::register_passkey_api))
        .route("/api/auth/passkey/login", post(passkey::login_passkey_api))
        .route("/api/auth/passkey/list", get(passkey::list_user_passkeys_api))
        .route("/api/auth/passkey/:id", delete(passkey::delete_passkey_api))
        // Net Worth & Capital Assets
        .route("/netWorth", get(net_worth::get_net_worth_page))
        .route("/api/networth", get(net_worth::get_net_worth_api))
        .route("/api/networth/asset", post(net_worth::add_asset_api))
        .route("/netWorth/addAsset", post(net_worth::add_asset_form))
        .route("/netWorth/updateAsset/:id", post(net_worth::update_asset_endpoint))
        .route("/netWorth/binAsset/:id", delete(net_worth::bin_asset_endpoint))
        // Monzo Dig (Geotagged Heatmap & Category Histogram)
        .route("/dig", get(dig::get_dig_page))
        .route("/monzo-dig", get(dig::get_dig_page))
        .route("/api/dig/data", get(dig::get_dig_data_api))
        .route("/api/monzo-dig/data", get(dig::get_dig_data_api))
        // LegMon & Statement Upload Bridge
        .route("/api/legmon/status", get(statement::get_legmon_status_api))
        .route("/api/legmon/logs", get(statement::get_legmon_logs_api))
        .route("/api/statement/webhook", post(statement::handle_statement_webhook_api))
        .route("/api/bank/statement/pending", get(statement::get_pending_statements_api))
        .route("/api/bank/statement/:id/preview", get(statement::get_statement_preview_api))
        .route("/api/bank/statement/:id/confirm", post(statement::confirm_statement_api))
        .route("/api/bank/statement/:id/discard", post(statement::discard_statement_api))
        .route("/api/bank/statement/:id/revert", post(statement::revert_statement_handler))
        .route("/bank/statement/upload", post(statement::upload_statement_form))
        .route("/bank/statement/:id/confirm", post(statement::confirm_statement_api))
        .route("/bank/statement/:id/discard", post(statement::discard_statement_api))
        .route("/bank/statement/:id/revert", post(statement::revert_statement_handler))
        .route("/assets/*path", get(serve_asset_handler))
        .route("/public/*path", get(serve_asset_handler))
        .route("/favicon.ico", get(serve_favicon_handler))
        .route("/apple-touch-icon.png", get(serve_apple_touch_icon_handler))
        .route("/apple-touch-icon-precomposed.png", get(serve_apple_touch_icon_handler))
        .route("/site.webmanifest", get(serve_manifest_handler))
        // Time Travel
        .route("/timeTravel/start", post(time_travel::post_start_time_travel))
        .route(
            "/timeTravel/stop",
            get(time_travel::get_stop_time_travel).post(time_travel::get_stop_time_travel),
        )
        .layer(axum::middleware::from_fn(time_travel::enforce_time_travel_read_only))
        .layer(axum::middleware::map_response(apply_cache_control_headers))
        .with_state(state);

    let port: u16 = env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(9001);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("monmon-rs is listening on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

// Accounts Handlers
async fn list_accounts_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Account>>, (StatusCode, String)> {
    db::list_accounts(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_account_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Account>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::get_account(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Account not found or access denied: {}", e)))
}

async fn create_account_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut payload): Json<NewAccount>,
) -> Result<Json<Account>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, Some(&payload.user_id));
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    payload.user_id = user_id;
    db::create_account(&state.pool, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn update_account_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateAccount>,
) -> Result<Json<Account>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::update_account(&state.pool, id, &user_id, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Account not found or access denied: {}", e)))
}

async fn archive_account_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Account>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::archive_account(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Account not found or access denied: {}", e)))
}

async fn toggle_ledger_account_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Account>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::toggle_ledger_mode(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Account not found or access denied: {}", e)))
}

// Incomings Handlers
async fn list_incomings_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Incoming>>, (StatusCode, String)> {
    db::list_incomings(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_incoming_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Incoming>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::get_incoming(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Incoming not found or access denied: {}", e)))
}

async fn create_incoming_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut payload): Json<NewIncoming>,
) -> Result<Json<Incoming>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, Some(&payload.user_id));
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    payload.user_id = user_id;
    db::create_incoming(&state.pool, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn update_incoming_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateIncoming>,
) -> Result<Json<Incoming>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::update_incoming(&state.pool, id, &user_id, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Incoming not found or access denied: {}", e)))
}

async fn archive_incoming_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Incoming>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::archive_incoming(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Incoming not found or access denied: {}", e)))
}

// Outgoings Handlers
async fn list_outgoings_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Outgoing>>, (StatusCode, String)> {
    db::list_outgoings(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn list_rents_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Outgoing>>, (StatusCode, String)> {
    db::list_rents(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn list_bills_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Outgoing>>, (StatusCode, String)> {
    db::list_bills(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_outgoing_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::get_outgoing(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Outgoing not found or access denied: {}", e)))
}

async fn create_outgoing_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut payload): Json<NewOutgoing>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, Some(&payload.user_id));
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    payload.user_id = user_id;
    db::create_outgoing(&state.pool, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn update_outgoing_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateOutgoing>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::update_outgoing(&state.pool, id, &user_id, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Outgoing not found or access denied: {}", e)))
}

async fn archive_outgoing_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    let raw_uid = crate::pot::get_user_id_from_headers_or_default(&headers, None);
    let user_id = crate::spog::resolve_user_id(&state.pool, &raw_uid).await;
    db::archive_outgoing(&state.pool, id, &user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::FORBIDDEN, format!("Outgoing not found or access denied: {}", e)))
}

async fn pause_outgoing_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(payload): Json<PausePayload>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    db::pause_outgoing(&state.pool, id, &payload.user_id, &payload.reason)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn unpause_outgoing_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(payload): Json<UnpausePayload>,
) -> Result<Json<Outgoing>, (StatusCode, String)> {
    db::unpause_outgoing(&state.pool, id, &payload.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

// Balances Handlers
async fn list_balances_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<Balance>>, (StatusCode, String)> {
    db::list_balances(&state.pool, &query.user_id)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn create_balance_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<NewBalance>,
) -> Result<Json<Balance>, (StatusCode, String)> {
    db::create_balance(&state.pool, &payload)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn erratic_balances_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UserQuery>,
) -> Result<Json<Vec<ErraticBalance>>, (StatusCode, String)> {
    let threshold = query.threshold.unwrap_or(200.0);
    db::find_erratic_balances(&state.pool, &query.user_id, threshold)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_login_page(
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let return_to = query
        .get("return_to")
        .cloned()
        .unwrap_or_else(|| "/spog".to_string());

    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");

    let (auth_url, redirect_uri) = if host.contains("dryark.uk") {
        (
            "https://identity.dryark.uk/auth/v1/oidc/authorize".to_string(),
            "https://monmon.dryark.uk/callback".to_string(),
        )
    } else if let (Ok(au), Ok(ru)) = (env::var("AUTH_URL"), env::var("REDIRECT_URI")) {
        (au, ru)
    } else {
        (
            "http://localhost:8085/auth/v1/oidc/authorize".to_string(),
            format!("http://{}/callback", if host.is_empty() { "localhost:9000" } else { host }),
        )
    };

    let target = format!(
        "{}?client_id=monmon-web&redirect_uri={}&response_type=code&scope=openid+profile+email&state={}",
        auth_url,
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(&return_to)
    );

    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, target)
        .body(axum::body::Body::empty())
        .unwrap()
}

fn is_jwt_unexpired(id_token: &str) -> bool {
    let parts: Vec<&str> = id_token.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    let Some(decoded) = base64_url_decode(parts[1]) else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&decoded) else {
        return false;
    };
    let Some(exp) = val.get("exp").and_then(|v| v.as_i64()) else {
        return false;
    };
    let now_secs = chrono::Utc::now().timestamp();
    // Require at least 5 seconds remaining so Rauthy does not reject with "Token has expired"
    exp > now_secs + 5
}

async fn logout_handler(headers: HeaderMap) -> Response {
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");

    let (rauthy_logout_base, post_logout) = if host.contains("dryark.uk") {
        ("https://identity.dryark.uk/auth/v1/oidc/logout", "https://monmon.dryark.uk/")
    } else {
        ("http://localhost:8085/auth/v1/oidc/logout", "http://localhost:9000/")
    };

    // Extract the id_token cookie value from the Cookie header
    let id_token = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|cookie_str| {
            cookie_str.split(';').find_map(|pair| {
                let mut parts = pair.trim().splitn(2, '=');
                let name = parts.next()?.trim();
                let val = parts.next()?.trim();
                if name == "id_token" {
                    Some(val.to_string())
                } else {
                    None
                }
            })
        });

    // Build the query: post_logout_redirect_uri is primary.
    // Only include id_token_hint when the JWT has not expired; otherwise Rauthy rejects the request
    // with `{"error":"JwtToken","message":"Token has expired"}`.
    let logout_target = match id_token.filter(|t| is_jwt_unexpired(t)) {
        Some(token) => format!(
            "{}?post_logout_redirect_uri={}&id_token_hint={}",
            rauthy_logout_base,
            urlencoding::encode(post_logout),
            urlencoding::encode(&token)
        ),
        None => post_logout.to_string(),
    };

    let mut response = axum::response::Redirect::to(&logout_target).into_response();
    let resp_headers = response.headers_mut();

    let expired_cookies = [
        "id_token",
        "user_id",
        "monmon_session",
        "authenticated",
        "PLAY_SESSION",
    ];

    for name in expired_cookies {
        resp_headers.append(
            axum::http::header::SET_COOKIE,
            format!("{}=; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT", name)
                .parse()
                .unwrap(),
        );
    }

    if host.contains("dryark.uk") {
        resp_headers.append(
            header::HeaderName::from_static("clear-site-data"),
            header::HeaderValue::from_static("\"cache\""),
        );
    }

    response
}

#[derive(Template)]
#[template(path = "spog.html")]
struct SpogTemplate {
    #[allow(dead_code)]
    username: String,
    metrics: spog::SpogMetrics,
    pace: spog::SpendingPaceMetrics,
    is_fresh_account: bool,
}

// SPOG Handlers
async fn get_spog_metrics(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<spog::SpogMetrics>, (StatusCode, String)> {
    let user_id = crate::pot::get_user_id_from_headers_or_default(
        &headers,
        query.get("userId").or_else(|| query.get("user_id")).map(|s| s.as_str()),
    );
    let (effective_date, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of_opt = if is_time_travel { Some(effective_date) } else { None };

    spog::calculate_spog_as_of(&state.pool, &user_id, as_of_opt)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_spending_pace(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<spog::SpendingPaceMetrics>, (StatusCode, String)> {
    let user_id = crate::pot::get_user_id_from_headers_or_default(
        &headers,
        query.get("userId").or_else(|| query.get("user_id")).map(|s| s.as_str()),
    );
    let (effective_date, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of_opt = if is_time_travel { Some(effective_date) } else { None };

    spog::calculate_spending_pace_as_of(&state.pool, &user_id, as_of_opt)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_spog_page(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers)
        && !query.contains_key("userId")
        && !query.contains_key("user_id")
    {
        return Ok(crate::landing::auth_redirect(Some("/spog")).await.into_response());
    }

    let user_id = crate::pot::get_user_id_from_headers_or_default(
        &headers,
        query.get("userId").or_else(|| query.get("user_id")).map(|s| s.as_str()),
    );
    let (effective_date, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of_opt = if is_time_travel { Some(effective_date) } else { None };

    let metrics = spog::calculate_spog_as_of(&state.pool, &user_id, as_of_opt)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let pace = spog::calculate_spending_pace_as_of(&state.pool, &user_id, as_of_opt)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let resolved = spog::resolve_user_id(&state.pool, &user_id).await;
    let accounts_count: i64 = sqlx::query_scalar("SELECT count(*) FROM account WHERE (userid = $1 OR user_id = $1)")
        .bind(&resolved)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let is_fresh_account = accounts_count == 0;

    let tmpl = SpogTemplate {
        username: user_id,
        metrics,
        pace,
        is_fresh_account,
    };

    tmpl.render()
        .map(|h| Html(h).into_response())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn get_spending_pace_page_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Html<String>, (StatusCode, String)> {
    if !crate::management::is_authenticated(&headers) {
        return Ok(Html(format!(
            "<script>window.location.href = '/login?return_to=/spendingPace';</script>"
        )));
    }
    let user_id = crate::pot::get_user_id_from_headers_or_default(
        &headers,
        query.get("userId").or_else(|| query.get("user_id")).map(|s| s.as_str()),
    );
    let cycle_offset: i32 = query
        .get("cycle")
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let (effective_date, is_time_travel) = crate::time_travel::get_effective_date(&headers);
    let as_of = if is_time_travel { Some(effective_date) } else { None };
    spog::get_spending_pace_page(&state, &user_id, cycle_offset, as_of).await
}

async fn apply_cache_control_headers(response: Response) -> Response {
    let mut response = response;
    let headers = response.headers_mut();
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-cache, no-store, must-revalidate, max-age=0"),
        );
        headers.insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
        headers.insert(header::EXPIRES, header::HeaderValue::from_static("0"));
    }
    response
}

async fn serve_asset_handler(
    axum::extract::Path(path): axum::extract::Path<String>,
    req: axum::extract::Request,
) -> Response {
    if path.contains("..") {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }

    // Check if filename has a build hash, e.g. name.<hash>.ext
    let mut is_hashed = false;
    let target_path = if let Some(dot_idx) = path.rfind('.') {
        let (prefix, ext) = path.split_at(dot_idx);
        let ext = &ext[1..];
        if let Some(second_dot_idx) = prefix.rfind('.') {
            let (stem, possible_hash) = prefix.split_at(second_dot_idx);
            let possible_hash = &possible_hash[1..];
            if possible_hash.len() >= 6 && possible_hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                is_hashed = true;
                format!("{}.{}", stem, ext)
            } else {
                path.clone()
            }
        } else {
            path.clone()
        }
    } else {
        path.clone()
    };

    if req.uri().query().map(|q| q.contains("v=")).unwrap_or(false) {
        is_hashed = true;
    }

    let base_dir = if std::path::Path::new("public").exists() {
        "public"
    } else {
        "../../public"
    };

    let file_path = std::path::Path::new(base_dir).join(&target_path);
    if !file_path.is_file() {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    }

    let contents = match tokio::fs::read(&file_path).await {
        Ok(c) => c,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read asset").into_response(),
    };

    let content_type = match file_path.extension().and_then(|s| s.to_str()).unwrap_or("") {
        "js" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "eot" => "application/vnd.ms-fontobject",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    };

    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    contents.hash(&mut hasher);
    let etag = format!("\"{:x}\"", hasher.finish());

    if let Some(if_none_match) = req.headers().get(header::IF_NONE_MATCH) {
        if if_none_match.to_str().map(|s| s == etag).unwrap_or(false) {
            let mut res = StatusCode::NOT_MODIFIED.into_response();
            let h = res.headers_mut();
            h.insert(header::ETAG, etag.parse().unwrap());
            if is_hashed {
                h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("public, max-age=31536000, immutable"));
            } else {
                h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache, must-revalidate"));
            }
            return res;
        }
    }

    let mut response = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        contents,
    ).into_response();

    let headers = response.headers_mut();
    headers.insert(header::ETAG, etag.parse().unwrap());
    if is_hashed {
        headers.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("public, max-age=31536000, immutable"));
    } else {
        headers.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache, must-revalidate"));
    }

    response
}

async fn serve_apple_touch_icon_handler(req: axum::extract::Request) -> Response {
    serve_asset_handler(axum::extract::Path("images/apple-touch-icon.png".to_string()), req).await
}

async fn serve_favicon_handler(req: axum::extract::Request) -> Response {
    serve_asset_handler(axum::extract::Path("images/favicon.png".to_string()), req).await
}

async fn serve_manifest_handler(req: axum::extract::Request) -> Response {
    serve_asset_handler(axum::extract::Path("site.webmanifest".to_string()), req).await
}

pub fn render_service_worker_script(template: &str, build_hash: &str) -> String {
    template.replace("__MONMON_BUILD_HASH__", build_hash)
}

pub fn build_sw_response(body: String) -> Response {
    let mut response = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        body,
    )
        .into_response();

    let headers = response.headers_mut();
    headers.insert(
        header::HeaderName::from_static("service-worker-allowed"),
        header::HeaderValue::from_static("/"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-store, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
    headers.insert(header::EXPIRES, header::HeaderValue::from_static("0"));

    response
}

async fn serve_service_worker_handler() -> Response {
    let sw_path = if std::path::Path::new("public/javascripts/sw.js").is_file() {
        "public/javascripts/sw.js"
    } else if std::path::Path::new("../../public/javascripts/sw.js").is_file() {
        "../../public/javascripts/sw.js"
    } else {
        return (StatusCode::NOT_FOUND, "Service worker not found").into_response();
    };

    let template = match tokio::fs::read_to_string(sw_path).await {
        Ok(content) => content,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to read service worker",
            )
                .into_response()
        }
    };

    let rendered = render_service_worker_script(&template, BUILD_HASH);
    build_sw_response(rendered)
}

/// Returns a JSON `{ "ok": true, "redirect": redirect_to }` response when `Accept`
/// requests `application/json`, or a `303 See Other` redirect otherwise.
pub fn mutation_redirect_or_json(headers: &HeaderMap, redirect_to: &str) -> Response {
    let wants_json = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("application/json"))
        .unwrap_or(false);
    if wants_json {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "redirect": redirect_to })),
        )
            .into_response()
    } else {
        axum::response::Redirect::to(redirect_to).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_service_worker_injects_build_hash() {
        let template = "const MONMON_BUILD_HASH = '__MONMON_BUILD_HASH__';";
        let rendered = render_service_worker_script(template, "abc123def");
        assert_eq!(rendered, "const MONMON_BUILD_HASH = 'abc123def';");
        assert!(!rendered.contains("__MONMON_BUILD_HASH__"));

        let resp = build_sw_response(rendered);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/javascript; charset=utf-8")
        );
        let cc = resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(cc.contains("no-store"));
        assert_eq!(
            resp.headers()
                .get("Service-Worker-Allowed")
                .and_then(|v| v.to_str().ok()),
            Some("/")
        );
    }

    #[tokio::test]
    async fn test_logout_handler_sets_clear_site_data_only_on_dryark() {
        let mut prod_headers = HeaderMap::new();
        prod_headers.insert("host", "monmon.dryark.uk".parse().unwrap());
        let prod_resp = logout_handler(prod_headers).await;
        assert_eq!(
            prod_resp
                .headers()
                .get("Clear-Site-Data")
                .and_then(|v| v.to_str().ok()),
            Some("\"cache\"")
        );

        let mut local_headers = HeaderMap::new();
        local_headers.insert("host", "localhost:9000".parse().unwrap());
        let local_resp = logout_handler(local_headers).await;
        assert!(local_resp.headers().get("Clear-Site-Data").is_none());
    }

    #[tokio::test]
    async fn test_logout_handler_skips_rauthy_when_id_token_is_expired() {
        // Payload: {"sub":"u1","exp":1000000000} (expired in 2001)
        let expired_jwt = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ1MSIsImV4cCI6MTAwMDAwMDAwMH0.sig";
        let mut headers = HeaderMap::new();
        headers.insert("host", "monmon.dryark.uk".parse().unwrap());
        headers.insert(
            header::COOKIE,
            format!("id_token={}; user_id=u1", expired_jwt).parse().unwrap(),
        );
        let resp = logout_handler(headers).await;
        let loc = resp
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(
            loc, "https://monmon.dryark.uk/",
            "Expired id_token must redirect directly to post_logout without hitting Rauthy's JwtToken expired error"
        );

        // Payload: {"sub":"u1","exp":4102444800} (expires in 2100)
        let future_jwt = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ1MSIsImV4cCI6NDEwMjQ0NDgwMH0.sig";
        let mut valid_headers = HeaderMap::new();
        valid_headers.insert("host", "monmon.dryark.uk".parse().unwrap());
        valid_headers.insert(
            header::COOKIE,
            format!("id_token={}; user_id=u1", future_jwt).parse().unwrap(),
        );
        let valid_resp = logout_handler(valid_headers).await;
        let valid_loc = valid_resp
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            valid_loc.starts_with("https://identity.dryark.uk/auth/v1/oidc/logout"),
            "Unexpired id_token must redirect through Rauthy OIDC logout with id_token_hint"
        );
        assert!(valid_loc.contains("id_token_hint="));
    }

    #[tokio::test]
    async fn test_mutation_redirect_or_json_returns_json_when_requested() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, "application/json".parse().unwrap());
        let resp = mutation_redirect_or_json(&headers, "/myOutgoings");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json, serde_json::json!({ "ok": true, "redirect": "/myOutgoings" }));
    }

    #[test]
    fn test_mutation_redirect_or_json_returns_see_other_by_default() {
        let headers = HeaderMap::new();
        let resp = mutation_redirect_or_json(&headers, "/myOutgoings");
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            resp.headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/myOutgoings")
        );
    }

    #[test]
    fn test_no_get_mutating_routes_in_main_rs() {
        let src = include_str!("main.rs");
        let router_section = src.split("#[cfg(test)]").next().unwrap_or(src);
        let mutating_routes = [
            "/binOutgoing/:id",
            "/binAccount/:id",
            "/binIncoming/:id",
            "/balance/:id/delete",
            "/unpauseOutgoing/:id",
            "/binPlan/:id",
            "/binPot/:id",
            "/binPreset/:id",
            "/binSavingsPlanItem/:id",
            "/binSavingsPlan/:id",
            "/netWorth/binAsset/:id",
            "/plans/updateSavingsPayoffPercentage",
        ];
        for route in mutating_routes {
            let needle = format!("\"{}\"", route);
            for line in router_section.lines() {
                if line.contains(&needle) {
                    assert!(
                        !line.contains("get("),
                        "Mutating route {} must not be wired with get(: {}",
                        route,
                        line.trim()
                    );
                }
            }
        }
    }

    #[test]
    fn test_spog_template_renders_living_off_savings_labels_and_preserves_normal_mode() {
        let mut metrics = spog::SpogMetrics {
            incoming_total: money::Pence::from_pounds_f64(2150.00),
            outgoing_total: money::Pence::from_pounds_f64(1200.00),
            yearly_bills_reserve: money::Pence::from_pounds_f64(150.00),
            yearly_bills_reserve_account: None,
            yearly_bills_reserve_tooltip: None,
            yearly_bills_count: 1,
            cycle_yearly_bills_coverage: Default::default(),
            surplus: money::Pence::from_pounds_f64(800.00),
            baseline: money::Pence::from_pounds_f64(2150.00),
            bills_only_baseline: money::Pence::from_pounds_f64(1550.00),
            savings_plan_total: money::Pence::ZERO,
            savings_plan_items: vec![],
            next_pay_day: 25,
            next_pay_date: "2026-12-24".to_string(),
            days_between_paydays: 30,
            max_per_day: money::Pence::from_pounds_f64(26.67),
            max_per_week: money::Pence::from_pounds_f64(186.69),
            max_per_month: money::Pence::from_pounds_f64(800.00),
            completed_outgoings: money::Pence::ZERO,
            pending_outgoings: money::Pence::ZERO,
            bills_cost: money::Pence::from_pounds_f64(600.00),
            rent_cost: money::Pence::from_pounds_f64(600.00),
            monthly_pot_left_per_day: money::Pence::from_pounds_f64(26.67),
            baseline_diff_total: money::Pence::ZERO,
            is_behind_baseline: false,
            absolute_baseline_diff_total: money::Pence::ZERO,
            total_available_debit: money::Pence::ZERO,
            total_available_credit: money::Pence::ZERO,
            credit_balance: money::Pence::ZERO,
            credit_limit: money::Pence::ZERO,
            credit_usage: money::Pence::ZERO,
            liquid_savings_pot: money::Pence::from_pounds_f64(10000.00),
            total_savings_pot: money::Pence::from_pounds_f64(10000.00),
            account_groups: vec![],
            spending_plan: None,
            spent_this_month: money::Pence::ZERO,
            days_until_next_payday: 22,
            days_since_last_payday: 8,
            is_payday_today: false,
            payday_transfers_count: 1,
            payday_transfers_total: money::Pence::from_pounds_f64(150.00),
            living_off_savings_active: true,
        };
        let pace = spog::SpendingPaceMetrics {
            spent_this_month: money::Pence::ZERO,
            actual_daily_spend: money::Pence::ZERO,
            daily_overspend: money::Pence::ZERO,
            is_overspent_daily: false,
            absolute_daily_overspend: money::Pence::ZERO,
            baseline_diff_total: money::Pence::ZERO,
            is_behind_baseline: false,
            absolute_baseline_diff_total: money::Pence::ZERO,
            days_since_last_payday: 8,
        };

        let active_html = SpogTemplate {
            username: "demo".to_string(),
            metrics: metrics.clone(),
            pace: pace.clone(),
            is_fresh_account: false,
        }
        .render()
        .expect("active spog template renders");
        assert!(active_html.contains("id=\"spog-savings-drawdown-cell\""));
        assert!(active_html.contains("Savings Drawdown"));
        assert!(active_html.contains("id=\"spog-savings-plan-paused-note\""));
        assert!(active_html.contains("Savings Plan transfers are paused"));

        metrics.living_off_savings_active = false;
        let normal_html = SpogTemplate {
            username: "demo".to_string(),
            metrics: metrics.clone(),
            pace,
            is_fresh_account: false,
        }
        .render()
        .expect("normal spog template renders");
        assert!(!normal_html.contains("spog-savings-drawdown-cell"));
        assert!(!normal_html.contains("Savings Drawdown"));
        assert!(!normal_html.contains("spog-savings-plan-paused-note"));
        assert!(normal_html.contains("Income (£2150.00)"));

        // Serde backward compatibility: missing livingOffSavingsActive defaults to false
        metrics.living_off_savings_active = true;
        let mut val = serde_json::to_value(&metrics).unwrap();
        val.as_object_mut().unwrap().remove("livingOffSavingsActive");
        let parsed: spog::SpogMetrics = serde_json::from_value(val).unwrap();
        assert!(!parsed.living_off_savings_active);
    }
}
