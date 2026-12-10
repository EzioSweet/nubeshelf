use actix_web::{App, HttpServer, middleware::Logger, web::Data};
use anyhow::{Context, Result};
use nubeshelf::cli::{self, AdminCommand, Command};
use nubeshelf::{build_app_state, configure_app};

/// Renders the bind address as a URL for the startup line.
///
/// Two reasons it is not the bare `host:port`: VS Code's output-based
/// port detection scans terminal output for URLs, so a bare `host:port`
/// is never auto-forwarded from a remote window; and an unspecified
/// bind (`0.0.0.0`, `::`) is a wildcard, not a place a browser can go —
/// `localhost` is the reachable name for it. A listen string that is
/// not an IP socket address (a hostname) is passed through untouched.
fn listen_url(listen: &str) -> String {
    match listen.parse::<std::net::SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            format!("http://localhost:{}", addr.port())
        }
        Ok(addr) => format!("http://{addr}"),
        Err(_) => format!("http://{listen}"),
    }
}

/// Sends this crate's and the access log's lines to stderr at `info`
/// unless `RUST_LOG` says otherwise: stdout stays reserved for the one
/// thing it exists for in `admin recovery` (the token), so the log must
/// never share it. The default filter names only our targets — a plain
/// `info` would also surface actix-server's per-worker shutdown chatter,
/// which says nothing an operator can act on. `RUST_LOG=debug` (or
/// `info`) widens it again when a problem is actually being chased. The
/// filter is a debugging knob only — no setting is read from the
/// environment.
fn init_logging() {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("nubeshelf=info,actix_web=info"),
    )
    .target(env_logger::Target::Stderr)
    .init();
}

#[actix_web::main]
async fn main() {
    init_logging();
    if let Err(err) = run().await {
        // `{:#}` prints the whole anyhow chain (context + source) in one
        // line; returning the error instead would let the runtime print a
        // second, untimestamped copy.
        log::error!("{err:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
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

    let server = HttpServer::new(move || {
        let state = state.clone();
        App::new()
            // The access log uses `%U` (path only) and a custom method
            // replacement rather than the default `%r` (whole request
            // line): the query string carries the OAuth `code` on
            // `/api/auth/callback`, and that must never reach the log.
            .wrap(
                Logger::new("%a \"%{METHOD}xi %U\" %s %b %T")
                    .custom_request_replace("METHOD", |req| req.method().to_string()),
            )
            .configure(move |cfg| configure_app(cfg, state.clone()))
    })
    .bind(&cfg.listen)
    .with_context(|| format!("bind {}", cfg.listen))?;

    log::info!(
        "nubeshelf v{} listening on {} (data_dir: {})",
        env!("CARGO_PKG_VERSION"),
        listen_url(&cfg.listen),
        cfg.data_dir.display()
    );
    server.run().await.context("http server failed")?;
    log::info!("nubeshelf stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::listen_url;

    #[test]
    fn unspecified_binds_become_localhost_urls() {
        // `0.0.0.0:8080` is the server default; a browser (or VS Code's
        // forwarded address) cannot use the wildcard itself.
        assert_eq!(listen_url("0.0.0.0:8080"), "http://localhost:8080");
        assert_eq!(listen_url("[::]:8080"), "http://localhost:8080");
    }

    #[test]
    fn concrete_binds_pass_through_as_urls() {
        assert_eq!(listen_url("127.0.0.1:8080"), "http://127.0.0.1:8080");
        assert_eq!(listen_url("[::1]:8080"), "http://[::1]:8080");
        assert_eq!(listen_url("192.0.2.10:9000"), "http://192.0.2.10:9000");
    }

    #[test]
    fn hostname_binds_are_not_rewritten() {
        assert_eq!(listen_url("localhost:8080"), "http://localhost:8080");
    }
}
