fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", vmlab_hv_viewer::Options::HELP);
        return Ok(());
    }
    vmlab_hv_viewer::open_log();
    let options = vmlab_hv_viewer::Options::parse(args)?;
    if options.app_control.is_some() {
        // App mode exits with the program's code (apps console B3). A code
        // that a process status cannot carry, a Windows NTSTATUS for one,
        // is a failure.
        let code = vmlab_hv_viewer::app_shell::run(options)?;
        std::process::exit(if (0..=255).contains(&code) { code } else { 1 });
    }
    vmlab_hv_viewer::shell::run(options)
}
