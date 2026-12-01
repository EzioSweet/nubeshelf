use one_go::cli;

fn main() {
    let cfg = match cli::parse(std::env::args_os()) {
        Ok(cfg) => cfg,
        Err(err) => err.exit(),
    };

    println!("listen: {}", cfg.listen);
    println!("data_dir: {}", cfg.data_dir.display());

    // The HTTP server is wired up in a later task.
    std::process::exit(0);
}
