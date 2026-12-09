pub mod api;
pub mod cookies;
pub mod guard;
pub mod rate_limit;
pub mod r#static;
pub mod stream;

use actix_web::web::ServiceConfig;

use crate::web::api::{
    add_favorite, add_recent, admin_enrollment, admin_enrollment_confirm, admin_migrate,
    admin_otp_start, admin_recover, auth_callback, auth_start, config, get_settings, list,
    list_favorites, list_recent, login, logout, me, preview_file, put_progress, put_settings,
    raw_text, remove_favorite, setup, setup_cancel, setup_confirm, setup_qr, stream_file,
    thumb_url, unlock,
};

pub fn configure_routes(cfg: &mut ServiceConfig) {
    cfg.service(config)
        .service(setup)
        .service(setup_qr)
        .service(setup_confirm)
        .service(setup_cancel)
        // The legacy-instance doors (spec §5.4): a site password, and a token minted on the host.
        .service(admin_migrate)
        .service(admin_recover)
        // Replacing a live authenticator (spec §5.4 OTP 重置): the code from the old one starts it.
        .service(admin_otp_start)
        .service(admin_enrollment)
        .service(admin_enrollment_confirm)
        .service(login)
        .service(logout)
        .service(me)
        .service(auth_start)
        .service(auth_callback)
        .service(get_settings)
        .service(put_settings)
        .service(list)
        .service(unlock)
        .service(stream_file)
        .service(preview_file)
        .service(raw_text)
        .service(thumb_url)
        .service(put_progress)
        .service(list_favorites)
        .service(add_favorite)
        .service(remove_favorite)
        .service(list_recent)
        .service(add_recent);
}
