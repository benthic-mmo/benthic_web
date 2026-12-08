use confirm_email::validate_token;

#[derive(Deserialize)]
struct ConfirmQuery {
    token: String,
}

async fn confirm(
    query: web::Query<ConfirmQuery>,
    session: Session,
    token_key: web::Data<String>,
) -> HttpResponse {
    let secret = token_key.get_ref().clone();

    match validate_token(query.token.clone(), secret) {
        Ok(email) => {
            // A user clicked a valid, unexpired confirmation link.
            //
            // For now, log them in directly. A real implementation would
            // look up the pending user by email in a database, mark the
            // account verified, and only then issue a session.
            let user = UserSession {
                first_name: String::from("Verified"), // TODO: pull from stored pending user
                last_name: String::new(),
                logged_in: true,
                verified: true,
                permissions: Permission::User,
            };

            if session.insert("user", &user).is_err() {
                return redirect_with_error("/login", "session_error");
            }

            log::info!("confirm: verified email {email}");
            HttpResponse::SeeOther()
                .insert_header(("Location", "/"))
                .finish()
        }
        Err(e) => {
            log::warn!("confirm: token validation failed: {e}");
            redirect_with_error("/signup", "invalid_or_expired_token")
        }
    }
}
