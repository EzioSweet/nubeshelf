use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

/// Command line arguments for the nubeshelf server.
///
/// `--listen` and `--data-dir` are `global` so both spellings of the same thing work: the server's
/// `nubeshelf --listen ... --data-dir ...`, and the subcommand's `nubeshelf admin recovery --data-dir ...`.
/// Without `global`, clap would only accept each argument in the position its own level declares.
#[derive(Debug, Parser)]
pub struct Cli {
    /// Address to bind the HTTP server to.
    #[arg(long, default_value = "0.0.0.0:8080", global = true)]
    pub listen: String,

    /// Directory used for local metadata storage.
    #[arg(long, default_value = "./data", global = true)]
    pub data_dir: PathBuf,

    /// A host-local maintenance command. Runs instead of the server: `nubeshelf` exits when it is done.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The top level of the CLI's subcommands.
///
/// One namespace so the spelling is `nubeshelf admin recovery` — a command a human types once, at a
/// terminal, on the machine the server runs on — and not `nubeshelf recovery`, which reads like
/// something a remote caller could invoke. The nesting exists for that spelling alone; the payload
/// is what actually runs.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Host-local administration. The service must be stopped: sled takes an exclusive lock on the
    /// data directory.
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
}

/// The host-local commands.
#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Issue a one-time recovery token for a lost authenticator.
    ///
    /// Only usable with shell access to the machine the server runs on: the token is printed to
    /// stdout and stored only as a hash, and it is redeemed at `POST /api/admin/recover` from any
    /// browser within fifteen minutes.
    Recovery,
}

/// Parse command line arguments, returning clap's error instead of exiting.
pub fn parse<I, T>(iter: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(iter)
}

/// `nubeshelf admin recovery`: mint a one-time recovery token for the instance in `data_dir`.
///
/// Returns the token for the caller to print, which keeps the "a secret reaches stdout only" rule
/// auditable in one place: `main` prints what this returns and nothing else, and nothing here ever
/// logs it.
///
/// The store is flushed *before* returning, so a crash cannot leave a human holding a token the
/// store never kept. The return happens only after the data directory is reopened and closed by
/// this function, so the subsequent server start finds a settled sled.
pub fn recovery(data_dir: &Path) -> Result<String> {
    let store = crate::store::Store::open(data_dir)
        .with_context(|| format!("open data dir {}", data_dir.display()))?;
    // The HMAC key the redemption compares against, read (or created) exactly as the server does:
    // a token hashed under a different key could never be redeemed.
    let session_secret = store.ensure_session_secret()?;
    let (token, expires_at) = crate::admin::issue_recovery_token(&store, &session_secret)?;
    // Durable first, printed second. `set_recovery_ticket` is a buffered insert.
    store.flush()?;
    if expires_at <= crate::store::now_secs() {
        // Only reachable if the clock jumped backwards while we were working; the ticket would be
        // born dead, and printing a token that cannot be redeemed is worse than failing.
        anyhow::bail!("the recovery ticket expired before it could be issued");
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = parse(["nubeshelf".to_string()]).unwrap();
        assert_eq!(c.listen, "0.0.0.0:8080");
        assert_eq!(c.data_dir, PathBuf::from("./data"));
        assert!(c.command.is_none());
    }

    #[test]
    fn overrides() {
        let args: [String; 5] = [
            "nubeshelf".into(),
            "--listen".into(),
            "127.0.0.1:9000".into(),
            "--data-dir".into(),
            "/tmp/x".into(),
        ];
        let c = parse(args).unwrap();
        assert_eq!(c.listen, "127.0.0.1:9000");
        assert_eq!(c.data_dir, PathBuf::from("/tmp/x"));
        assert!(c.command.is_none());
    }

    /// The recovery command parses in the form the operator is told to type, arguments before the
    /// subcommand and after it alike.
    #[test]
    fn recovery_takes_the_data_dir_before_or_after_the_subcommand() {
        let before = parse(["nubeshelf", "--data-dir", "/tmp/x", "admin", "recovery"]).unwrap();
        assert!(matches!(
            before.command,
            Some(Command::Admin {
                command: AdminCommand::Recovery
            })
        ));
        assert_eq!(before.data_dir, PathBuf::from("/tmp/x"));
        // The listen default is still the server's, because the subcommand does not own it.
        assert_eq!(before.listen, "0.0.0.0:8080");

        let after = parse(["nubeshelf", "admin", "recovery", "--data-dir", "/tmp/x"]).unwrap();
        assert!(matches!(
            after.command,
            Some(Command::Admin {
                command: AdminCommand::Recovery
            })
        ));
        assert_eq!(after.data_dir, PathBuf::from("/tmp/x"));

        // And with no data dir at all, the server's default applies here too.
        let bare = parse(["nubeshelf", "admin", "recovery"]).unwrap();
        assert_eq!(bare.data_dir, PathBuf::from("./data"));
    }

    #[test]
    fn an_unknown_subcommand_is_rejected() {
        assert!(parse(["nubeshelf", "admin", "nope"]).is_err());
        assert!(parse(["nubeshelf", "nope"]).is_err());
        // The bare `admin` level is not itself a command.
        assert!(parse(["nubeshelf", "admin"]).is_err());
    }

    /// The digit sequence the operator is told to type really selects the command, and nothing else
    /// reaches it: a run with no subcommand is the server.
    #[test]
    fn only_the_recovery_spelling_selects_the_command() {
        let parsed = parse(["nubeshelf", "admin", "recovery"]).unwrap();
        let Some(Command::Admin {
            command: AdminCommand::Recovery,
        }) = parsed.command
        else {
            panic!("admin recovery did not parse to the command");
        };
    }

    /// The command writes a ticket and prints a token, and the token is what a redemption needs.
    #[test]
    fn recovery_issues_a_redeemable_token() {
        let dir = tempfile::tempdir().unwrap();
        let token = recovery(dir.path()).expect("issue a token");
        assert!(!token.is_empty());

        let store = crate::store::Store::open(dir.path()).unwrap();
        let secret = store.ensure_session_secret().unwrap();
        let ticket = store
            .get_recovery_ticket()
            .unwrap()
            .expect("a ticket is stored");
        assert_eq!(ticket.token_hash, crate::admin::hash_token(&secret, &token));
        assert_eq!(
            store.session_version().unwrap(),
            0,
            "issuing a token is not a revocation"
        );
    }
}
