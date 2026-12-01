pub mod cache;
pub mod cli;
pub mod graph;
pub mod store;
pub mod util;
pub mod web;

use actix_web::{get, web::ServiceConfig, HttpResponse, Responder};

#[get("/api/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok()
        .content_type("application/json")
        .body(r#"{"ok":true}"#)
}

pub fn configure_app(cfg: &mut ServiceConfig) {
    cfg.service(health);
}
