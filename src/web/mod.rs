pub mod api;
pub mod cookies;
pub mod guard;
pub mod stream;

use actix_web::web::ServiceConfig;

use crate::web::api::{
    config, list, login, logout, me, preview_file, raw_text, setup, stream_file, thumb_url, unlock,
};

pub fn configure_routes(cfg: &mut ServiceConfig) {
    cfg.service(config)
        .service(setup)
        .service(login)
        .service(logout)
        .service(me)
        .service(list)
        .service(unlock)
        .service(stream_file)
        .service(preview_file)
        .service(raw_text)
        .service(thumb_url);
}
