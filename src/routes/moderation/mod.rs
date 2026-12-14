use actix_web::web;

use crate::routes::moderation::{
    email_moderation::{email_create_ban, email_delete_ban, moderation_email},
    users_moderation::{
        mod_approve_user, mod_change_email, mod_delete_user, mod_disable_login, mod_generate_grid,
        mod_link_grid, mod_reject_user, mod_resend_confirmation, mod_reset_password, mod_set_role,
        mod_users,
    },
};

mod email_db;
mod email_moderation;
mod email_templates;
pub mod users_db;
pub mod users_moderation;
mod users_templates;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/moderation")
            .route("/users", web::get().to(mod_users))
            .route("/users/approve", web::post().to(mod_approve_user))
            .route("/users/delete", web::post().to(mod_delete_user))
            .route("/users/reset_password", web::post().to(mod_reset_password))
            .route("/users/reject", web::post().to(mod_reject_user))
            .route("/users/change_email", web::post().to(mod_change_email))
            .route("/users/link_grid", web::post().to(mod_link_grid))
            .route("/users/generate_grid", web::post().to(mod_generate_grid))
            .route(
                "/users/resend-confirmation",
                web::post().to(mod_resend_confirmation),
            )
            .route("/users/disable_login", web::post().to(mod_disable_login))
            .route("/users/role", web::post().to(mod_set_role))
            .route("/email", web::get().to(moderation_email))
            .route("/email/bans/delete", web::post().to(email_delete_ban))
            .route("/email/bans/create", web::post().to(email_create_ban)),
    );
}
