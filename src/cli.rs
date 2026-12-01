use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;

/// Command line arguments for the one-go server.
#[derive(Debug, Parser)]
pub struct Cli {
    /// Address to bind the HTTP server to.
    #[arg(long, default_value = "0.0.0.0:8080")]
    pub listen: String,

    /// Directory used for local metadata storage.
    #[arg(long, default_value = "./data")]
    pub data_dir: PathBuf,
}

/// Parse command line arguments, returning clap's error instead of exiting.
pub fn parse<I, T>(iter: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(iter)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults() {
        let c = parse(["one-go".to_string()]).unwrap();
        assert_eq!(c.listen, "0.0.0.0:8080");
        assert_eq!(c.data_dir, PathBuf::from("./data"));
    }
    #[test]
    fn overrides() {
        let args: [String; 5] = [
            "one-go".into(),
            "--listen".into(),
            "127.0.0.1:9000".into(),
            "--data-dir".into(),
            "/tmp/x".into(),
        ];
        let c = parse(args).unwrap();
        assert_eq!(c.listen, "127.0.0.1:9000");
        assert_eq!(c.data_dir, PathBuf::from("/tmp/x"));
    }
}
