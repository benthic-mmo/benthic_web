use actix_session::{Session, SessionMiddleware, storage::CookieSessionStore};
use actix_web::{
    App, HttpResponse, HttpServer,
    cookie::Key,
    web::{self, Form, Path},
};
use rust_embed::RustEmbed;
use serde::Deserialize;
use std::env;

#[derive(RustEmbed)]
#[folder = "site/_site/"]
struct JekyllAssets;

#[derive(Deserialize)]
struct LoginForm {
    first_name: String,
    last_name: String,
    password: String,
}

const SIDEBAR_GUEST: &str = include_str!("../site/_includes/navbars/guest.html");
const SIDEBAR_MARKER: &str = "<!-- NAVBAR_AUTH -->";

const HEADER_GUEST: &str = include_str!("../site/_includes/headers/guest.html");
const HEADER_MARKER: &str = "<!--HEADER_AUTH-->";

fn inject_sidebar(html: &str) -> String {
    let Some(idx) = html.find(SIDEBAR_MARKER) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len() + 256);
    out.push_str(&html[..idx]);
    out.push_str(SIDEBAR_GUEST);
    out.push_str(&html[idx + SIDEBAR_MARKER.len()..]);
    out
}

fn inject_header(html: &str) -> String {
    let Some(idx) = html.find(HEADER_MARKER) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len() + 256);
    out.push_str(&html[..idx]);
    out.push_str(HEADER_GUEST);
    out.push_str(&html[idx + HEADER_MARKER.len()..]);
    out
}

async fn serve_index() -> HttpResponse {
    serve_file("index.html").await
}

async fn serve_page(path: Path<String>) -> HttpResponse {
    let mut target = path.into_inner();
    if target.is_empty() || target.ends_with('/') {
        target.push_str("index.html");
    } else if !target.contains('.') {
        target.push_str("/index.html");
    }
    serve_file(&target).await
}

async fn serve_file(target: &str) -> HttpResponse {
    let Some(file) = JekyllAssets::get(target) else {
        return HttpResponse::NotFound().finish();
    };

    if !target.ends_with(".html") {
        return HttpResponse::Ok()
            .content_type(content_type_for(target))
            .body(file.data.into_owned());
    }

    let html = String::from_utf8_lossy(&file.data);
    let rendered = inject_sidebar(&html);
    let rendered = inject_header(&rendered);

    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(rendered)
}

fn content_type_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") | None => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("woff2") => "font/woff2",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let secret_key = env::var("SESSION_KEY")
        .map(|k| Key::from(k.as_bytes()))
        .unwrap_or_else(|_| Key::generate());

    println!("benthic_web listening on http://127.0.0.1:8080");

    HttpServer::new(move || {
        App::new()
            .wrap(
                SessionMiddleware::builder(CookieSessionStore::default(), secret_key.clone())
                    .cookie_secure(false)
                    .cookie_http_only(true)
                    .build(),
            )
            .route("/login", web::post().to(login))
            .route("/", web::get().to(serve_index))
            .route("/{path:.*}", web::get().to(serve_page))
    })
    .bind(("127.0.0.1", 8080))?
    .run()
    .await
}

async fn login(form: Form<LoginForm>, session: Session) -> HttpResponse {
    if form.first_name.is_empty() || form.password.is_empty() {
        return HttpResponse::SeeOther()
            .insert_header(("Location", "/login?error=missing_credentials"))
            .finish();
    }

    session
        .insert("user", format!("{} {}", form.first_name, form.last_name))
        .unwrap();
    session.insert("logged_in", true).unwrap();

    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}
