use crate::routes::routes_db::{UserRow, find_by_token};
use crate::{Permission, RedirectTarget, UserSession};
use actix_session::SessionExt;
use actix_web::HttpResponse;
use actix_web::http::header;
use actix_web::{Error, FromRequest, HttpRequest, dev::Payload, error::ErrorForbidden};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use sqlx::SqlitePool;
use std::future::{Ready, ready};

pub fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let hash = Argon2::default()
        .hash_password(password.as_bytes())?
        .to_string();
    Ok(hash)
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[derive(Debug)]
pub enum TokenError {
    Invalid,
    Db(sqlx::Error),
}

pub async fn resolve_token(
    pool: &SqlitePool,
    token: &str,
    secret: String,
) -> Result<Option<UserRow>, TokenError> {
    confirm_email::validate_token(token.to_owned(), secret).map_err(|_| TokenError::Invalid)?;
    find_by_token(pool, token).await.map_err(TokenError::Db)
}

// TODO: currently nothing requires admin, but it will
//
//pub struct RequireAdmin(pub UserSession);
//impl FromRequest for RequireAdmin {
//    type Error = Error;
//    type Future = Ready<Result<Self, Self::Error>>;
//
//    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
//        let session = req.get_session();
//        let user = session
//            .get::<UserSession>("user")
//            .ok()
//            .flatten()
//            .filter(|u| u.logged_in && u.verified);
//
//        match user {
//            Some(u) if u.permissions.at_least(Permission::Admin) => ready(Ok(RequireAdmin(u))),
//            Some(_) => ready(Err(ErrorForbidden("admin required"))),
//            None => ready(Err(actix_web::error::ErrorUnauthorized("login required"))),
//        }
//    }
//}

pub struct RequireModerator(pub UserSession);
impl FromRequest for RequireModerator {
    type Error = Error;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let session = req.get_session();
        let user = session
            .get::<UserSession>("user")
            .ok()
            .flatten()
            .filter(|u| u.logged_in && u.verified);

        match user {
            Some(u) if u.permissions.at_least(Permission::Moderator) => {
                ready(Ok(RequireModerator(u)))
            }
            Some(_) => ready(Err(ErrorForbidden("moderator required"))),
            None => ready(Err(actix_web::error::InternalError::from_response(
                "login required",
                HttpResponse::Found()
                    .append_header((header::LOCATION, RedirectTarget::Login.path().into_owned()))
                    .finish(),
            )
            .into())),
        }
    }
}
