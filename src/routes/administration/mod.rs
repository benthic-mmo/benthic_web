use actix_web::{HttpResponse, Responder, web};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::{ConsoleConfig, SiteConfig};

#[derive(Clone)]
pub struct AdminState {
    pub client: reqwest::Client,
    pub config: web::Data<SiteConfig>,
    pub sessions: Arc<Mutex<HashMap<String, (ConsoleKind, String)>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleKind {
    Robust,
    OpenSim,
}

impl ConsoleKind {
    fn port(&self, console: &ConsoleConfig) -> i64 {
        match self {
            ConsoleKind::Robust => console.robust_port,
            ConsoleKind::OpenSim => console.opensim_port,
        }
    }
}

#[derive(Deserialize)]
pub struct SessionForm {
    pub kind: ConsoleKindForm,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleKindForm {
    Robust,
    Opensim,
}

impl From<ConsoleKindForm> for ConsoleKind {
    fn from(k: ConsoleKindForm) -> Self {
        match k {
            ConsoleKindForm::Robust => ConsoleKind::Robust,
            ConsoleKindForm::Opensim => ConsoleKind::OpenSim,
        }
    }
}

#[derive(Deserialize)]
pub struct CommandForm {
    pub command: String,
    pub token: String,
}

#[derive(Deserialize)]
pub struct TokenForm {
    pub token: String,
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/admin/session", web::post().to(admin_open_session))
        .route("/admin/session/close", web::post().to(admin_close_session))
        .route("/admin/command", web::post().to(admin_run_command));
}

async fn admin_open_session(
    state: web::Data<AdminState>,
    form: web::Form<SessionForm>,
) -> impl Responder {
    let Some(console) = state.config.console.as_ref() else {
        return HttpResponse::BadRequest()
            .json(serde_json::json!({ "error": "console not configured" }));
    };

    let kind: ConsoleKind = form.kind.into();
    let base = format!(
        "{}:{}",
        console.url.trim_end_matches('/'),
        kind.port(console)
    );

    let resp = state
        .client
        .post(format!("{}/StartSession/", base))
        .form(&[
            ("USER", console.user.as_str()),
            ("PASS", console.pass.as_str()),
        ])
        .send()
        .await;

    let body = match resp {
        Ok(r) => r.text().await.unwrap_or_default(),
        Err(e) => {
            return HttpResponse::BadGateway().json(serde_json::json!({ "error": e.to_string() }));
        }
    };

    let session_id = match extract_tag(&body, "SessionID") {
        Some(id) => id,
        None => {
            return HttpResponse::BadGateway().json(serde_json::json!({ "error": "no SessionID" }));
        }
    };

    let token = Uuid::new_v4().to_string();
    state
        .sessions
        .lock()
        .unwrap()
        .insert(token.clone(), (kind, session_id));

    HttpResponse::Ok().json(serde_json::json!({ "token": token }))
}

async fn admin_run_command(
    state: web::Data<AdminState>,
    form: web::Form<CommandForm>,
) -> impl Responder {
    let Some(console) = state.config.console.as_ref() else {
        return HttpResponse::BadRequest()
            .json(serde_json::json!({ "error": "console not configured" }));
    };

    let (kind, session_id) = {
        let map = state.sessions.lock().unwrap();
        match map.get(&form.token) {
            Some(v) => v.clone(),
            None => return HttpResponse::BadRequest().body("unknown session"),
        }
    };

    let base = format!(
        "{}:{}",
        console.url.trim_end_matches('/'),
        kind.port(console)
    );
    let read_url = format!("{}/ReadResponses/{}/", base, session_id);

    let _ = state.client.post(&read_url).send().await;

    if let Err(e) = state
        .client
        .post(format!("{}/SessionCommand/", base))
        .form(&[
            ("ID", session_id.as_str()),
            ("COMMAND", form.command.as_str()),
        ])
        .send()
        .await
    {
        return HttpResponse::BadGateway().body(format!("SessionCommand: {}", e));
    }

    let mut body = String::new();
    for attempt in 0..20 {
        actix_web::rt::time::sleep(std::time::Duration::from_millis(if attempt == 0 {
            100
        } else {
            150
        }))
        .await;

        match state.client.post(&read_url).send().await {
            Ok(r) => {
                body = r.text().await.unwrap_or_default();
                if body.contains("<Line ") {
                    break;
                }
            }
            Err(e) => return HttpResponse::BadGateway().body(format!("ReadResponses: {}", e)),
        }
    }
    HttpResponse::Ok().body(console_lines(&body))
}
async fn admin_close_session(
    state: web::Data<AdminState>,
    form: web::Form<TokenForm>,
) -> impl Responder {
    state.sessions.lock().unwrap().remove(&form.token);
    HttpResponse::NoContent().finish()
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

fn console_lines(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;

    while let Some(start) = rest.find("<Line ") {
        let after_open = &rest[start + 6..];

        let Some(tag_end) = after_open.find('>') else {
            break;
        };
        let attrs = &after_open[..tag_end];

        let after_attrs = &after_open[tag_end + 1..];
        let Some(close_start) = after_attrs.find("</Line>") else {
            break;
        };
        let text = unescape_xml(&after_attrs[..close_start]);

        let level = extract_attr(attrs, "Level").unwrap_or_else(|| "normal".to_string());
        let is_input = extract_attr(attrs, "Input")
            .map(|v| v == "true")
            .unwrap_or(false);

        if !is_input {
            if level == "normal" {
                out.push_str(&text);
            } else {
                out.push_str(&format!("[{}] {}", level, text));
            }
            out.push('\n');
        }

        rest = &after_attrs[close_start + 7..];
    }

    if out.is_empty() { xml.to_string() } else { out }
}

fn extract_attr(attrs: &str, key: &str) -> Option<String> {
    let needle = format!("{}=\"", key);
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')? + start;
    Some(attrs[start..end].to_string())
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
