pub mod api;
pub mod cookies;
pub mod guard;
pub mod stream;

use actix_web::web::ServiceConfig;

use crate::web::api::{
    auth_callback, auth_start, config, get_settings, list, login, logout, me, preview_file,
    put_settings, raw_text, setup, stream_file, thumb_url, unlock,
};

pub fn configure_routes(cfg: &mut ServiceConfig) {
    cfg.service(config)
        .service(setup)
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
        .service(thumb_url);
}
