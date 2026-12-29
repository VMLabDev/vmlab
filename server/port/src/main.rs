//! `vmlab-port`, the program of the port service.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use vmlab_link::accounts;
use vmlab_link::pairing::ServerAddress;
use vmlab_port::limits;
use vmlab_port::service::{Listen, Options, Service, StartError, System};

/// The version of the release, which `build/dist.sh` gives, else of the crate.
const BUILD: &str = match option_env!("VMLAB_PORT_BUILD") {
    Some(build) => build,
    None => env!("CARGO_PKG_VERSION"),
};

const HELP: &str = "\
vmlab-port: the port service of vmlab's server mode

UNFINISHED. Server mode is not in any release. `vmlab server install` sets this
program up as a service.

It owns the network port of a server and passes each connection to the account
that the key of the client belongs to. It runs in an account of its own, never
as root.

Options:
  --port <number>      The port, on all addresses [default: 8655]
  --listen <address>   One address and port in place of --port
  --address <host[:port]>  The address that a pairing gives to the client
                       [default: the one with the default route]
  --state <folder>     Key and list of clients [default: /var/lib/vmlab-port]
  --run <folder>       The socket for the accounts [default: /run/vmlab-port]
  --help, --version
";

fn main() -> ExitCode {
    let options = match read(std::env::args_os().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vmlab-port: {error}. See vmlab-port --help");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vmlab-port: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `None` when there was only something to print.
fn read(mut words: impl Iterator<Item = std::ffi::OsString>) -> Result<Option<Options>, String> {
    let mut options = Options {
        build: BUILD.into(),
        listen: Listen::Port(limits::PORT),
        address: None,
        state: "/var/lib/vmlab-port".into(),
        run: accounts::FOLDER.into(),
    };
    while let Some(word) = words.next() {
        let word = word.to_string_lossy().into_owned();
        let mut value = || words.next().ok_or(format!("{word} needs a value"));
        let text = |value: std::ffi::OsString| {
            let text = value.into_string();
            text.map_err(|_| format!("the value of {word} is no text"))
        };
        match word.as_str() {
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("vmlab-port {}", options.build);
                return Ok(None);
            }
            "--port" => {
                let port = text(value()?)?.parse().ok().filter(|port| *port != 0);
                options.listen = Listen::Port(port.ok_or("this is no port")?);
            }
            "--listen" => {
                let address: Result<SocketAddr, _> = text(value()?)?.parse();
                let address = address.map_err(|_| "--listen needs an address and a port")?;
                options.listen = Listen::Address(address);
            }
            "--address" => {
                let address = text(value()?)?;
                ServerAddress::read(&address, limits::PORT).map_err(|e| e.to_string())?;
                options.address = Some(address);
            }
            "--state" => options.state = PathBuf::from(value()?),
            "--run" => options.run = PathBuf::from(value()?),
            _ => return Err(format!("{word} is no option")),
        }
    }
    Ok(Some(options))
}

fn run(options: &Options) -> Result<(), Box<dyn std::error::Error>> {
    if nix::unistd::geteuid().is_root() {
        return Err(StartError::Root.into());
    }
    // One thread moves about 1 GB/s and more, and few keep the memory low.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let service = Service::open(options, System)?;
        eprintln!(
            "listening on {}, the key of this server is {}",
            service.address()?,
            service.key().fingerprint()
        );
        service.run().await;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Result<Option<Options>, String> {
        read(text.split_whitespace().map(Into::into))
    }

    #[test]
    fn the_options_are_read() {
        let options = words("").unwrap().unwrap();
        assert_eq!(options.listen, Listen::Port(8655));
        assert_eq!(options.run.to_str(), Some("/run/vmlab-port"));
        let options = words("--port 9000 --state /a --run /b").unwrap().unwrap();
        assert_eq!(options.listen, Listen::Port(9000));
        assert_eq!(options.state.to_str(), Some("/a"));
        let options = words("--listen 127.0.0.1:0").unwrap().unwrap();
        assert_eq!(
            options.listen,
            Listen::Address("127.0.0.1:0".parse().unwrap())
        );
        let options = words("--address lab.example").unwrap().unwrap();
        assert_eq!(options.address.as_deref(), Some("lab.example"));
        for bad in [
            "--port",
            "--port 0",
            "--port 70000",
            "--listen 1",
            "--address a;b",
            "-x",
            "a",
        ] {
            assert!(words(bad).is_err(), "{bad}");
        }
    }
}
