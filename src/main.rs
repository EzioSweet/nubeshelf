use actix_web::{web::Data, App, HttpServer};
use anyhow::{Context, Result};
use nubeshelf::cli::{self, AdminCommand, Command};
use nubeshelf::{build_app_state, configure_app};

#[actix_web::main]
async fn main() -> Result<()> {
    let cfg = match cli::parse(std::env::args_os()) {
        Ok(cfg) => cfg,
        Err(err) => err.exit(),
    };
    // A maintenance command runs instead of the server, on one thread, and exits. The token is the
    // only thing printed for `recovery`: stdout carries the secret and nothing else does — not the
    // log, not an error message. A human copies it into `/admin/recover`.
    match cfg.command {
        Some(Command::Admin {
            command: AdminCommand::Recovery,
        }) => {
            let token = cli::recovery(&cfg.data_dir)?;
            println!("{token}");
            return Ok(());
        }
        None => {}
    }
    let state = Data::new(build_app_state(&cfg.data_dir)?);

    HttpServer::new(move || {
        let state = state.clone();
        App::new().configure(move |cfg| configure_app(cfg, state.clone()))
    })
    .bind(&cfg.listen)
    .with_context(|| format!("bind {}", cfg.listen))?
    .run()
    .await
    .context("http server failed")
}
