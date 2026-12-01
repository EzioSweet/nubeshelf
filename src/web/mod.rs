pub mod api;
pub mod cookies;
pub mod guard;

use actix_web::web::ServiceConfig;

use crate::web::api::{config, list, login, logout, me, setup, unlock};

pub fn configure_routes(cfg: &mut ServiceConfig) {
    cfg.service(config)
        .service(setup)
        .service(login)
        .service(logout)
        .service(me)
        .service(list)
        .service(unlock);
}
