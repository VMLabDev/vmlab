//! `vmlab.exe`: runs vmlab in WSL, with the words, the folder, the input and the output
//! of its caller.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() {
    match windows::run() {
        Ok(code) => std::process::exit(code),
        Err(problem) => {
            eprintln!("{problem}");
            std::process::exit(vmlab_windows::NOT_RUN);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This is the vmlab command for Windows.");
    std::process::exit(vmlab_windows::NOT_RUN);
}
